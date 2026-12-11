// SPDX-License-Identifier: GPL-3.0-only
//! ScreenCast response sequencing and connection identity checks. The adapter
//! must supply the bus-assigned sender, not a value from the signal body.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    CreateSession,
    SelectSources,
    Start,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stop {
    Cancelled,
    Abandoned,
    Rejected,
    InvalidResult,
    Closed,
    PortalConnectionLost,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ResultPayload<'a> {
    Session(&'a str),
    Selected,
    Started {
        node_ids: &'a [u32],
    },
    /// First choice on v6+: one property slot per authorized stream.
    StartedWithSerials {
        series: &'a [Option<u64>],
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Progress {
    Ignored,
    SessionCreated,
    SourcesSelected,
    StreamsGranted,
    Stopped(Stop),
}

/// Normalized metadata from a signal received on the same authenticated bus
/// as the gate. The adapter must decode these fields from the message header.
#[derive(Clone, Copy, Debug)]
pub struct SignalHeader<'a> {
    pub sender: &'a str,
    pub path: &'a str,
    pub interface: &'a str,
    pub member: &'a str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SignalBody<'a> {
    Response {
        status: u32,
        result: ResultPayload<'a>,
    },
    Closed,
    OwnerChanged {
        name: &'a str,
        old: &'a str,
        new: &'a str,
    },
}

pub struct SessionGate {
    client_component: String,
    portal_owner: String,
    expected_session: String,
    used_requests: Vec<String>,
    pending: Option<(Stage, String)>,
    created: Option<String>,
    selected: bool,
    nodes: Vec<u32>,
    serials: Vec<u64>,
    portal_version: u32,
    stopped: bool,
}

fn object_component(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn unique_name(name: &str) -> Option<&str> {
    let body = name.strip_prefix(':')?;
    (name.len() <= 255
        && body.contains('.')
        && body.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        }))
    .then_some(body)
}

fn valid_path(path: &str, namespace: &str, client_component: &str) -> bool {
    let Some(suffix) = path.strip_prefix(namespace) else {
        return false;
    };
    path.len() <= 256
        && suffix
            .split_once('/')
            .is_some_and(|(owner, token)| owner == client_component && object_component(token))
}

impl SessionGate {
    /// Confirm version and unique names on the same connection before creating a gate.
    /// Use a fresh, caller-chosen session_handle_token and send it in CreateSession.
    /// Start a new gate and use fresh tokens after disconnect or a portal owner change.
    pub fn for_version(
        client_name: &str,
        portal_owner: &str,
        session_token: &str,
        portal_version: u32,
    ) -> Option<Self> {
        if portal_version == 0 {
            return None;
        }
        let client_component = unique_name(client_name)?.replace('.', "_");
        unique_name(portal_owner)?;
        if client_name == portal_owner || !object_component(&client_component) {
            return None;
        }
        let namespace = "/org/freedesktop/portal/desktop/session/";
        if session_token.len() > 256 || !object_component(session_token) {
            return None;
        }
        let expected_session = format!("{namespace}{client_component}/{session_token}");
        if expected_session.len() > 256 {
            return None;
        }
        Some(Self {
            client_component,
            expected_session,
            used_requests: Vec::new(),
            portal_owner: portal_owner.to_owned(),
            pending: None,
            created: None,
            selected: false,
            nodes: Vec::new(),
            serials: Vec::new(),
            portal_version,
            stopped: false,
        })
    }

    /// A new gate must be created for a new user-initiated capture attempt.
    pub fn arm(&mut self, stage: Stage, expected_request: &str) -> bool {
        if self.pending.is_some()
            || self.stopped
            || !self.nodes.is_empty()
            || !self.serials.is_empty()
            || self.used_requests.iter().any(|p| p == expected_request)
            || !valid_path(
                expected_request,
                "/org/freedesktop/portal/desktop/request/",
                &self.client_component,
            )
        {
            return false;
        }
        let correct = match stage {
            Stage::CreateSession => self.created.is_none(),
            Stage::SelectSources => self.created.is_some() && !self.selected,
            Stage::Start => self.selected,
        };
        if correct {
            self.used_requests.push(expected_request.to_owned());
            self.pending = Some((stage, expected_request.to_owned()));
        }
        correct
    }

    /// Retire the current request after local cancellation or timeout.
    /// Call before sending Request.Close: the portal need not send a Response
    /// after a close. A timer for a different or completed request is ignored.
    /// The caller must still close any known portal objects on the pinned owner.
    pub fn abandon_request(&mut self, request: &str) -> Progress {
        if self
            .pending
            .as_ref()
            .is_none_or(|(_, path)| path != request)
        {
            return Progress::Ignored;
        }
        self.pending = None;
        self.stopped = true;
        Progress::Stopped(Stop::Abandoned)
    }

    /// Route supported D-Bus signals by exact header identity and typed body.
    /// Unrelated messages must not consume a pending request or revoke a grant.
    pub fn handle_signal(&mut self, header: SignalHeader<'_>, body: SignalBody<'_>) -> Progress {
        match (header.interface, header.member, body) {
            (
                "org.freedesktop.portal.Request",
                "Response",
                SignalBody::Response { status, result },
            ) => self.response(header.sender, header.path, status, result),
            ("org.freedesktop.portal.Session", "Closed", SignalBody::Closed) => {
                self.closed(header.sender, header.path)
            }
            (
                "org.freedesktop.DBus",
                "NameOwnerChanged",
                SignalBody::OwnerChanged { name, old, new },
            ) if header.path == "/org/freedesktop/DBus" => {
                self.owner_changed(header.sender, name, old, new)
            }
            _ => Progress::Ignored,
        }
    }

    pub fn response(
        &mut self,
        sender: &str,
        request: &str,
        status: u32,
        payload: ResultPayload<'_>,
    ) -> Progress {
        if sender != self.portal_owner {
            return Progress::Ignored;
        }
        let Some((stage, _)) = self.pending.as_ref().filter(|(_, path)| path == request) else {
            return Progress::Ignored;
        };
        let stage = *stage;
        self.pending = None;
        if status != 0 {
            self.stopped = true;
            return Progress::Stopped(if status == 1 {
                Stop::Cancelled
            } else {
                Stop::Rejected
            });
        }
        match (stage, payload) {
            (Stage::CreateSession, ResultPayload::Session(path))
                if path == self.expected_session =>
            {
                self.created = Some(path.to_owned());
                Progress::SessionCreated
            }
            (Stage::SelectSources, ResultPayload::Selected) => {
                self.selected = true;
                Progress::SourcesSelected
            }
            (Stage::Start, ResultPayload::Started { node_ids })
                if self.portal_version < 6 && !node_ids.is_empty() && node_ids.len() <= 64 =>
            {
                // 0 is the PipeWire core; u32::MAX is a wildcard, not a node.
                // Avoid handing duplicate sources to the caller.
                if node_ids
                    .iter()
                    .enumerate()
                    .any(|(i, id)| matches!(*id, 0 | u32::MAX) || node_ids[..i].contains(id))
                {
                    self.stopped = true;
                    return Progress::Stopped(Stop::InvalidResult);
                }
                self.nodes.extend_from_slice(node_ids);
                Progress::StreamsGranted
            }
            (Stage::Start, ResultPayload::StartedWithSerials { series })
                if self.portal_version >= 6 && !series.is_empty() && series.len() <= 64 =>
            {
                if series.iter().enumerate().any(|(i, serial)| {
                    matches!(serial, None | Some(0)) || series[..i].contains(serial)
                }) {
                    self.stopped = true;
                    return Progress::Stopped(Stop::InvalidResult);
                }
                self.serials.extend(series.iter().flatten().copied());
                Progress::StreamsGranted
            }
            _ => {
                self.stopped = true;
                Progress::Stopped(Stop::InvalidResult)
            }
        }
    }

    pub fn closed(&mut self, sender: &str, session: &str) -> Progress {
        if sender != self.portal_owner || self.created.as_deref() != Some(session) {
            return Progress::Ignored;
        }
        self.pending = None;
        self.nodes.clear();
        self.serials.clear();
        self.stopped = true;
        Progress::Stopped(Stop::Closed)
    }

    /// Apply a NameOwnerChanged signal with its bus-assigned sender. The
    /// adapter must also verify the daemon's object path, interface and member.
    pub fn owner_changed(&mut self, sender: &str, name: &str, old: &str, new: &str) -> Progress {
        if sender != "org.freedesktop.DBus"
            || name != "org.freedesktop.portal.Desktop"
            || old != self.portal_owner
            || old == new
        {
            return Progress::Ignored;
        }
        self.connection_lost()
    }

    /// Call on session bus disconnection or if ownership cannot be confirmed.
    /// A replacement owner must use a new, user-initiated session.
    pub fn connection_lost(&mut self) -> Progress {
        self.pending = None;
        self.created = None;
        self.selected = false;
        self.nodes.clear();
        self.serials.clear();
        self.stopped = true;
        Progress::Stopped(Stop::PortalConnectionLost)
    }

    /// Grant gates a later OpenPipeWireRemote call; it does not prove capture.
    pub fn may_open_remote(&self) -> bool {
        self.remote_grant().is_some()
    }

    /// Borrow the current portal owner's capture target. Use the exact session,
    /// unique owner and typed stream targets; never open an unrestricted remote.
    /// The adapter must recheck ownership and stop active streams on closure
    /// and disconnection. This describes the grant, not a connection or FD.
    pub fn remote_grant(&self) -> Option<RemoteGrant<'_>> {
        if self.stopped {
            return None;
        }
        let targets = if !self.serials.is_empty() {
            StreamTargets::Serials(&self.serials)
        } else if !self.nodes.is_empty() {
            StreamTargets::LegacyNodeIds(&self.nodes)
        } else {
            return None;
        };
        Some(RemoteGrant {
            portal_owner: &self.portal_owner,
            session: self.created.as_deref()?,
            targets,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RemoteGrant<'a> {
    pub portal_owner: &'a str,
    pub session: &'a str,
    pub targets: StreamTargets<'a>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StreamTargets<'a> {
    /// Portal v1–5 only.
    LegacyNodeIds(&'a [u32]),
    /// PipeWire object.serial; connect through target.object on v6+.
    Serials(&'a [u64]),
}

#[cfg(test)]
mod tests {
    use super::*;
    const PORTAL: &str = ":1.42";
    const CREATE: &str = "/org/freedesktop/portal/desktop/request/1_9/create";
    const SELECT: &str = "/org/freedesktop/portal/desktop/request/1_9/select";
    const START: &str = "/org/freedesktop/portal/desktop/request/1_9/start";
    const SESSION: &str = "/org/freedesktop/portal/desktop/session/1_9/stream";

    fn selected(gate: &mut SessionGate) {
        assert!(gate.arm(Stage::CreateSession, CREATE));
        assert_eq!(
            gate.response(PORTAL, CREATE, 0, ResultPayload::Session(SESSION)),
            Progress::SessionCreated
        );
        assert!(gate.arm(Stage::SelectSources, SELECT));
        assert_eq!(
            gate.response(PORTAL, SELECT, 0, ResultPayload::Selected),
            Progress::SourcesSelected
        );
    }

    #[test]
    fn unrelated_duplicate_and_wrong_sequence_signals_do_not_grant() {
        let mut gate = SessionGate::for_version(":1.9", PORTAL, "stream", 5).unwrap();
        assert!(!gate.arm(Stage::Start, START));
        selected(&mut gate);
        assert!(!gate.arm(Stage::SelectSources, SELECT));
        assert!(gate.arm(Stage::Start, START));
        assert_eq!(
            gate.response(
                PORTAL,
                SELECT,
                0,
                ResultPayload::Started { node_ids: &[21] }
            ),
            Progress::Ignored
        );
        assert!(!gate.may_open_remote());
        assert_eq!(
            gate.response(PORTAL, START, 0, ResultPayload::Started { node_ids: &[21] }),
            Progress::StreamsGranted
        );
        assert!(gate.may_open_remote());
        assert_eq!(gate.closed(PORTAL, "/another/session"), Progress::Ignored);
        assert!(gate.may_open_remote());
        assert_eq!(
            gate.closed(PORTAL, SESSION),
            Progress::Stopped(Stop::Closed)
        );
        assert!(!gate.may_open_remote());
    }

    #[test]
    fn cancelled_and_malformed_responses_fail_closed() {
        for (status, count, why) in [
            (1, 1, Stop::Cancelled),
            (2, 1, Stop::Rejected),
            (0, 0, Stop::InvalidResult),
        ] {
            let mut gate = SessionGate::for_version(":1.9", PORTAL, "stream", 5).unwrap();
            selected(&mut gate);
            assert!(gate.arm(Stage::Start, START));
            assert_eq!(
                gate.response(
                    PORTAL,
                    START,
                    status,
                    ResultPayload::Started {
                        node_ids: &[21][..count]
                    }
                ),
                Progress::Stopped(why)
            );
            assert!(!gate.may_open_remote());
            assert!(!gate.arm(Stage::CreateSession, CREATE));
        }
    }
    #[test]
    fn binds_signals_to_portal_owner_and_paths_to_client() {
        let mut gate = SessionGate::for_version(":1.9", PORTAL, "stream", 5).unwrap();
        assert!(!gate.arm(
            Stage::CreateSession,
            "/org/freedesktop/portal/desktop/request/1_8/create"
        ));
        assert!(gate.arm(Stage::CreateSession, CREATE));
        assert_eq!(
            gate.response(":1.43", CREATE, 0, ResultPayload::Session(SESSION)),
            Progress::Ignored
        );
        assert_eq!(
            gate.response(
                PORTAL,
                CREATE,
                0,
                ResultPayload::Session("/org/freedesktop/portal/desktop/session/1_8/stream")
            ),
            Progress::Stopped(Stop::InvalidResult)
        );
        let mut gate = SessionGate::for_version(":1.9", PORTAL, "stream", 5).unwrap();
        selected(&mut gate);
        assert!(gate.arm(Stage::Start, START));
        assert_eq!(
            gate.response(
                ":1.43",
                START,
                0,
                ResultPayload::Started { node_ids: &[21] }
            ),
            Progress::Ignored
        );
        assert!(!gate.may_open_remote());
        assert_eq!(
            gate.response(PORTAL, START, 0, ResultPayload::Started { node_ids: &[21] }),
            Progress::StreamsGranted
        );
        assert_eq!(gate.closed(":1.43", SESSION), Progress::Ignored);
        assert!(gate.may_open_remote());
    }

    #[test]
    fn rejects_non_unique_or_malformed_connection_names() {
        for name in [
            "org.freedesktop.portal.Desktop",
            ":",
            ":1..9",
            ":1/9.8",
            ":1.9",
        ] {
            assert!(SessionGate::for_version(":1.9", name, "stream", 5).is_none());
        }
        assert!(SessionGate::for_version(":1.9", PORTAL, "stream", 5).is_some());
    }
    #[test]
    fn losing_portal_owner_revokes_a_grant_and_does_not_rearm() {
        let mut gate = SessionGate::for_version(":1.9", PORTAL, "stream", 5).unwrap();
        selected(&mut gate);
        assert!(gate.arm(Stage::Start, START));
        assert_eq!(
            gate.response(PORTAL, START, 0, ResultPayload::Started { node_ids: &[21] }),
            Progress::StreamsGranted
        );
        let service = "org.freedesktop.portal.Desktop";
        let bus = "org.freedesktop.DBus";
        for (sender, name, old, new) in [
            (":1.45", service, PORTAL, ""),
            (bus, "org.example.Other", PORTAL, ""),
            (bus, service, ":1.23", ""),
            (bus, service, PORTAL, PORTAL),
        ] {
            assert_eq!(
                gate.owner_changed(sender, name, old, new),
                Progress::Ignored
            );
            assert!(gate.may_open_remote());
        }
        assert_eq!(
            gate.owner_changed(bus, service, PORTAL, ":1.43"),
            Progress::Stopped(Stop::PortalConnectionLost)
        );
        assert!(!gate.may_open_remote());
        assert!(!gate.arm(Stage::CreateSession, CREATE));
    }

    #[test]
    fn abandoning_only_the_current_request_rejects_late_consent() {
        let mut gate = SessionGate::for_version(":1.9", PORTAL, "stream", 5).unwrap();
        selected(&mut gate);
        assert!(gate.arm(Stage::Start, START));
        assert_eq!(gate.abandon_request(SELECT), Progress::Ignored);
        assert_eq!(
            gate.abandon_request(START),
            Progress::Stopped(Stop::Abandoned)
        );
        assert_eq!(
            gate.response(PORTAL, START, 0, ResultPayload::Started { node_ids: &[21] }),
            Progress::Ignored
        );
        assert!(!gate.may_open_remote());
        assert!(!gate.arm(Stage::Start, START));
        assert_eq!(gate.abandon_request(START), Progress::Ignored);
    }

    #[test]
    fn a_stale_request_timer_cannot_cancel_an_existing_stream_grant() {
        let mut gate = SessionGate::for_version(":1.9", PORTAL, "stream", 5).unwrap();
        selected(&mut gate);
        assert!(gate.arm(Stage::Start, START));
        assert_eq!(
            gate.response(PORTAL, START, 0, ResultPayload::Started { node_ids: &[21] }),
            Progress::StreamsGranted
        );
        assert_eq!(gate.abandon_request(START), Progress::Ignored);
        assert!(gate.may_open_remote());
    }

    #[test]
    fn disconnect_while_pending_ignores_late_success() {
        let mut gate = SessionGate::for_version(":1.9", PORTAL, "stream", 5).unwrap();
        selected(&mut gate);
        assert!(gate.arm(Stage::Start, START));
        assert_eq!(
            gate.connection_lost(),
            Progress::Stopped(Stop::PortalConnectionLost)
        );
        assert_eq!(
            gate.response(PORTAL, START, 0, ResultPayload::Started { node_ids: &[21] }),
            Progress::Ignored
        );
        assert!(!gate.may_open_remote());
    }
}

#[cfg(test)]
mod stream_target_tests {
    use super::*;

    fn started(nodes: &[u32]) -> (SessionGate, Progress) {
        let mut gate = SessionGate::for_version(":1.7", ":1.8", "target", 5).unwrap();
        let request = |token| format!("/org/freedesktop/portal/desktop/request/1_7/{token}");
        let session = "/org/freedesktop/portal/desktop/session/1_7/target";
        for (stage, token, payload, expected) in [
            (
                Stage::CreateSession,
                "create",
                ResultPayload::Session(session),
                Progress::SessionCreated,
            ),
            (
                Stage::SelectSources,
                "select",
                ResultPayload::Selected,
                Progress::SourcesSelected,
            ),
        ] {
            let request = request(token);
            assert!(gate.arm(stage, &request));
            assert_eq!(gate.response(":1.8", &request, 0, payload), expected);
            assert!(gate.remote_grant().is_none());
        }
        let request = request("start");
        assert!(gate.arm(Stage::Start, &request));
        let result = gate.response(
            ":1.8",
            &request,
            0,
            ResultPayload::Started { node_ids: nodes },
        );
        (gate, result)
    }

    #[test]
    fn a_grant_preserves_portal_session_and_source_sequence() {
        let (mut gate, result) = started(&[42, 7, 8]);
        assert_eq!(result, Progress::StreamsGranted);
        let grant = gate.remote_grant().unwrap();
        assert_eq!(grant.portal_owner, ":1.8");
        assert_eq!(
            grant.session,
            "/org/freedesktop/portal/desktop/session/1_7/target"
        );
        assert_eq!(grant.targets, StreamTargets::LegacyNodeIds(&[42, 7, 8]));
        let session = grant.session.to_owned();
        assert_eq!(
            gate.closed(":1.8", &session),
            Progress::Stopped(Stop::Closed)
        );
        assert!(gate.remote_grant().is_none());
    }

    #[test]
    fn invalid_or_excessive_node_lists_never_grant() {
        let too_many: Vec<_> = (1..=65).collect();
        for invalid in [&[][..], &[0], &[u32::MAX], &[21, 21], &too_many] {
            let (gate, result) = started(invalid);
            assert_eq!(result, Progress::Stopped(Stop::InvalidResult));
            assert!(gate.remote_grant().is_none());
        }
    }
}

#[cfg(test)]
mod header_tests {
    use super::*;
    #[test]
    fn unrelated_headers_cannot_consume_reply_or_revoke_session() {
        const SEND: &str = ":1.42";
        const CREATE: &str = "/org/freedesktop/portal/desktop/request/1_9/create";
        const SELECT: &str = "/org/freedesktop/portal/desktop/request/1_9/select";
        const START: &str = "/org/freedesktop/portal/desktop/request/1_9/start";
        const SESSION: &str = "/org/freedesktop/portal/desktop/session/1_9/grant";
        let mut gate = SessionGate::for_version(":1.9", SEND, "grant", 5).unwrap();
        let create = SignalHeader {
            sender: SEND,
            path: CREATE,
            interface: "org.freedesktop.portal.Request",
            member: "Response",
        };
        let body = SignalBody::Response {
            status: 0,
            result: ResultPayload::Session(SESSION),
        };
        assert!(gate.arm(Stage::CreateSession, CREATE));
        for wrong in [
            SignalHeader {
                interface: "org.freedesktop.portal.Session",
                ..create
            },
            SignalHeader {
                member: "Closed",
                ..create
            },
            SignalHeader {
                sender: ":1.88",
                ..create
            },
            SignalHeader {
                path: SELECT,
                ..create
            },
        ] {
            assert_eq!(gate.handle_signal(wrong, body.clone()), Progress::Ignored);
        }
        assert_eq!(
            gate.handle_signal(create, SignalBody::Closed),
            Progress::Ignored
        );
        assert_eq!(gate.handle_signal(create, body), Progress::SessionCreated);
        assert!(gate.arm(Stage::SelectSources, SELECT));
        assert_eq!(
            gate.handle_signal(
                SignalHeader {
                    path: SELECT,
                    ..create
                },
                SignalBody::Response {
                    status: 0,
                    result: ResultPayload::Selected
                }
            ),
            Progress::SourcesSelected
        );
        assert!(gate.arm(Stage::Start, START));
        assert_eq!(
            gate.handle_signal(
                SignalHeader {
                    path: START,
                    ..create
                },
                SignalBody::Response {
                    status: 0,
                    result: ResultPayload::Started { node_ids: &[90] }
                }
            ),
            Progress::StreamsGranted
        );
        let bus = SignalHeader {
            sender: "org.freedesktop.DBus",
            path: "/org/freedesktop/DBus",
            interface: "org.freedesktop.DBus",
            member: "NameOwnerChanged",
        };
        let changed = SignalBody::OwnerChanged {
            name: "org.freedesktop.portal.Desktop",
            old: SEND,
            new: ":1.2",
        };
        for wrong in [
            SignalHeader {
                path: SESSION,
                ..bus
            },
            SignalHeader {
                member: "NameAcquired",
                ..bus
            },
            SignalHeader {
                interface: "org.freedesktop.portal.Session",
                ..bus
            },
            SignalHeader {
                sender: SEND,
                ..bus
            },
        ] {
            assert_eq!(
                gate.handle_signal(wrong, changed.clone()),
                Progress::Ignored
            );
            assert_eq!(
                gate.remote_grant().unwrap().targets,
                StreamTargets::LegacyNodeIds(&[90])
            );
        }
        assert_eq!(
            gate.handle_signal(bus, changed),
            Progress::Stopped(Stop::PortalConnectionLost)
        );
        assert!(gate.remote_grant().is_none());
    }
}

#[cfg(test)]
mod token_tests {
    use super::*;
    const PORTAL: &str = ":1.42";
    const CREATE: &str = "/org/freedesktop/portal/desktop/request/1_9/create";
    const SESSION: &str = "/org/freedesktop/portal/desktop/session/1_9/expected";

    #[test]
    fn only_the_requested_session_handle_is_accepted() {
        assert!(SessionGate::for_version(":1.9", PORTAL, "bad/token", 5).is_none());
        let mut gate = SessionGate::for_version(":1.9", PORTAL, "expected", 5).unwrap();
        assert!(gate.arm(Stage::CreateSession, CREATE));
        assert_eq!(
            gate.response(
                PORTAL,
                CREATE,
                0,
                ResultPayload::Session("/org/freedesktop/portal/desktop/session/1_9/other")
            ),
            Progress::Stopped(Stop::InvalidResult)
        );
        assert!(!gate.may_open_remote());
    }
    #[test]
    fn request_handles_are_not_reused_within_a_session() {
        let mut gate = SessionGate::for_version(":1.9", PORTAL, "expected", 5).unwrap();
        assert!(gate.arm(Stage::CreateSession, CREATE));
        assert_eq!(
            gate.response(PORTAL, CREATE, 0, ResultPayload::Session(SESSION)),
            Progress::SessionCreated
        );
        assert!(!gate.arm(Stage::SelectSources, CREATE));
        assert!(gate.arm(
            Stage::SelectSources,
            "/org/freedesktop/portal/desktop/request/1_9/select"
        ));
    }
}

#[cfg(test)]
mod serial_tests {
    use super::*;
    const CREATE: &str = "/org/freedesktop/portal/desktop/request/1_9/c";
    const SELECT: &str = "/org/freedesktop/portal/desktop/request/1_9/s";
    const START: &str = "/org/freedesktop/portal/desktop/request/1_9/t";
    const SESSION: &str = "/org/freedesktop/portal/desktop/session/1_9/seq";

    fn start(version: u32, result: ResultPayload<'_>) -> (SessionGate, Progress) {
        let mut gate = SessionGate::for_version(":1.9", ":1.42", "seq", version).unwrap();
        for (step, path, payload) in [
            (
                Stage::CreateSession,
                CREATE,
                ResultPayload::Session(SESSION),
            ),
            (Stage::SelectSources, SELECT, ResultPayload::Selected),
        ] {
            assert!(gate.arm(step, path));
            assert!(!matches!(
                gate.response(":1.42", path, 0, payload),
                Progress::Stopped(_)
            ));
        }
        assert!(gate.arm(Stage::Start, START));
        let p = gate.response(":1.42", START, 0, result);
        (gate, p)
    }

    #[test]
    fn v6_keeps_full_serial_and_never_falls_back_to_a_reusable_node_id() {
        let n = 1_u64 << 40;
        let (g, p) = start(
            6,
            ResultPayload::StartedWithSerials {
                series: &[Some(n), Some(n + 1)],
            },
        );
        assert_eq!(p, Progress::StreamsGranted);
        assert_eq!(
            g.remote_grant().unwrap().targets,
            StreamTargets::Serials(&[n, n + 1])
        );
        for bad in [
            ResultPayload::Started { node_ids: &[42] },
            ResultPayload::StartedWithSerials {
                series: &[Some(n), None],
            },
            ResultPayload::StartedWithSerials {
                series: &[Some(n), Some(n)],
            },
            ResultPayload::StartedWithSerials { series: &[Some(0)] },
        ] {
            let (g, p) = start(6, bad);
            assert_eq!(p, Progress::Stopped(Stop::InvalidResult));
            assert!(g.remote_grant().is_none());
        }
    }
    #[test]
    fn older_portal_uses_the_legacy_contract() {
        assert!(SessionGate::for_version(":1.9", ":1.42", "seq", 0).is_none());
        let (g, p) = start(5, ResultPayload::Started { node_ids: &[42] });
        assert_eq!(p, Progress::StreamsGranted);
        assert_eq!(
            g.remote_grant().unwrap().targets,
            StreamTargets::LegacyNodeIds(&[42])
        );
    }
}
