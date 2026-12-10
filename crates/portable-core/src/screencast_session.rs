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
    Rejected,
    InvalidResult,
    Closed,
    PortalConnectionLost,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ResultPayload<'a> {
    Session(&'a str),
    Selected,
    Started { stream_count: usize },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Progress {
    Ignored,
    SessionCreated,
    SourcesSelected,
    StreamsGranted,
    Stopped(Stop),
}

pub struct SessionGate {
    client_component: String,
    portal_owner: String,
    pending: Option<(Stage, String)>,
    created: Option<String>,
    selected: bool,
    granted: bool,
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
    /// Use only the unique names from the connection and GetNameOwner on the same bus.
    /// Start a new gate after disconnect or a portal owner change; never transfer a grant.
    pub fn new(client_name: &str, portal_owner: &str) -> Option<Self> {
        let client_component = unique_name(client_name)?.replace('.', "_");
        unique_name(portal_owner)?;
        if client_name == portal_owner || !object_component(&client_component) {
            return None;
        }
        Some(Self {
            client_component,
            portal_owner: portal_owner.to_owned(),
            pending: None,
            created: None,
            selected: false,
            granted: false,
            stopped: false,
        })
    }

    /// A new gate must be created for a new user-initiated capture attempt.
    pub fn arm(&mut self, stage: Stage, expected_request: &str) -> bool {
        if self.pending.is_some()
            || self.stopped
            || self.granted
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
            self.pending = Some((stage, expected_request.to_owned()));
        }
        correct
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
                if valid_path(
                    path,
                    "/org/freedesktop/portal/desktop/session/",
                    &self.client_component,
                ) =>
            {
                self.created = Some(path.to_owned());
                Progress::SessionCreated
            }
            (Stage::SelectSources, ResultPayload::Selected) => {
                self.selected = true;
                Progress::SourcesSelected
            }
            (Stage::Start, ResultPayload::Started { stream_count }) if stream_count > 0 => {
                self.granted = true;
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
        self.granted = false;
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
        self.granted = false;
        self.stopped = true;
        Progress::Stopped(Stop::PortalConnectionLost)
    }

    /// Grant gates a later OpenPipeWireRemote call; it does not prove capture.
    pub fn may_open_remote(&self) -> bool {
        self.granted && !self.stopped
    }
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
        let mut gate = SessionGate::new(":1.9", PORTAL).unwrap();
        assert!(!gate.arm(Stage::Start, START));
        selected(&mut gate);
        assert!(!gate.arm(Stage::SelectSources, SELECT));
        assert!(gate.arm(Stage::Start, START));
        assert_eq!(
            gate.response(
                PORTAL,
                SELECT,
                0,
                ResultPayload::Started { stream_count: 1 }
            ),
            Progress::Ignored
        );
        assert!(!gate.may_open_remote());
        assert_eq!(
            gate.response(PORTAL, START, 0, ResultPayload::Started { stream_count: 1 }),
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
            let mut gate = SessionGate::new(":1.9", PORTAL).unwrap();
            selected(&mut gate);
            assert!(gate.arm(Stage::Start, START));
            assert_eq!(
                gate.response(
                    PORTAL,
                    START,
                    status,
                    ResultPayload::Started {
                        stream_count: count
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
        let mut gate = SessionGate::new(":1.9", PORTAL).unwrap();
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
        let mut gate = SessionGate::new(":1.9", PORTAL).unwrap();
        selected(&mut gate);
        assert!(gate.arm(Stage::Start, START));
        assert_eq!(
            gate.response(
                ":1.43",
                START,
                0,
                ResultPayload::Started { stream_count: 1 }
            ),
            Progress::Ignored
        );
        assert!(!gate.may_open_remote());
        assert_eq!(
            gate.response(PORTAL, START, 0, ResultPayload::Started { stream_count: 1 }),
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
            assert!(SessionGate::new(":1.9", name).is_none());
        }
        assert!(SessionGate::new(":1.9", PORTAL).is_some());
    }
    #[test]
    fn losing_portal_owner_revokes_a_grant_and_does_not_rearm() {
        let mut gate = SessionGate::new(":1.9", PORTAL).unwrap();
        selected(&mut gate);
        assert!(gate.arm(Stage::Start, START));
        assert_eq!(
            gate.response(PORTAL, START, 0, ResultPayload::Started { stream_count: 1 }),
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
    fn disconnect_while_pending_ignores_late_success() {
        let mut gate = SessionGate::new(":1.9", PORTAL).unwrap();
        selected(&mut gate);
        assert!(gate.arm(Stage::Start, START));
        assert_eq!(
            gate.connection_lost(),
            Progress::Stopped(Stop::PortalConnectionLost)
        );
        assert_eq!(
            gate.response(PORTAL, START, 0, ResultPayload::Started { stream_count: 1 }),
            Progress::Ignored
        );
        assert!(!gate.may_open_remote());
    }
}
