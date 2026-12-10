// SPDX-License-Identifier: GPL-3.0-only
//! ScreenCast response sequencing only. The caller must authenticate the
//! desktop portal bus sender and install match rules before sending requests.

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

#[derive(Default)]
pub struct SessionGate {
    pending: Option<(Stage, String)>,
    created: Option<String>,
    selected: bool,
    granted: bool,
    stopped: bool,
}

fn valid_path(path: &str, namespace: &str) -> bool {
    let Some(suffix) = path.strip_prefix(namespace) else {
        return false;
    };
    path.len() <= 256
        && suffix.split('/').count() == 2
        && suffix.split('/').all(|part| {
            !part.is_empty() && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        })
}

impl SessionGate {
    /// A new gate must be created for a new user-initiated capture attempt.
    pub fn arm(&mut self, stage: Stage, expected_request: &str) -> bool {
        if self.pending.is_some()
            || self.stopped
            || self.granted
            || !valid_path(expected_request, "/org/freedesktop/portal/desktop/request/")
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

    pub fn response(&mut self, request: &str, status: u32, payload: ResultPayload<'_>) -> Progress {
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
                if valid_path(path, "/org/freedesktop/portal/desktop/session/") =>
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

    pub fn closed(&mut self, session: &str) -> Progress {
        if self.created.as_deref() != Some(session) {
            return Progress::Ignored;
        }
        self.pending = None;
        self.granted = false;
        self.stopped = true;
        Progress::Stopped(Stop::Closed)
    }

    /// Grant gates a later OpenPipeWireRemote call; it does not prove capture.
    pub fn may_open_remote(&self) -> bool {
        self.granted && !self.stopped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const CREATE: &str = "/org/freedesktop/portal/desktop/request/1_9/create";
    const SELECT: &str = "/org/freedesktop/portal/desktop/request/1_9/select";
    const START: &str = "/org/freedesktop/portal/desktop/request/1_9/start";
    const SESSION: &str = "/org/freedesktop/portal/desktop/session/1_9/stream";

    fn selected(gate: &mut SessionGate) {
        assert!(gate.arm(Stage::CreateSession, CREATE));
        assert_eq!(
            gate.response(CREATE, 0, ResultPayload::Session(SESSION)),
            Progress::SessionCreated
        );
        assert!(gate.arm(Stage::SelectSources, SELECT));
        assert_eq!(
            gate.response(SELECT, 0, ResultPayload::Selected),
            Progress::SourcesSelected
        );
    }

    #[test]
    fn unrelated_duplicate_and_wrong_sequence_signals_do_not_grant() {
        let mut gate = SessionGate::default();
        assert!(!gate.arm(Stage::Start, START));
        selected(&mut gate);
        assert!(!gate.arm(Stage::SelectSources, SELECT));
        assert!(gate.arm(Stage::Start, START));
        assert_eq!(
            gate.response(SELECT, 0, ResultPayload::Started { stream_count: 1 }),
            Progress::Ignored
        );
        assert!(!gate.may_open_remote());
        assert_eq!(
            gate.response(START, 0, ResultPayload::Started { stream_count: 1 }),
            Progress::StreamsGranted
        );
        assert!(gate.may_open_remote());
        assert_eq!(gate.closed("/another/session"), Progress::Ignored);
        assert!(gate.may_open_remote());
        assert_eq!(gate.closed(SESSION), Progress::Stopped(Stop::Closed));
        assert!(!gate.may_open_remote());
    }

    #[test]
    fn cancelled_and_malformed_responses_fail_closed() {
        for (status, count, why) in [
            (1, 1, Stop::Cancelled),
            (2, 1, Stop::Rejected),
            (0, 0, Stop::InvalidResult),
        ] {
            let mut gate = SessionGate::default();
            selected(&mut gate);
            assert!(gate.arm(Stage::Start, START));
            assert_eq!(
                gate.response(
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
}
