//! A transcript adapter that calls one `Session` directly.

use pg_service::{CallCtx, CancelToken, Session, SpellingMarks};

/// One session and the marks its service holds.
pub struct InProcess<'a>(pub &'a Session, pub SpellingMarks);

impl super::transcript::Adapter for InProcess<'_> {
    fn ready(&mut self) -> String {
        serde_json::to_string(&self.0.ready().with_spelling_marks(&self.1))
            .expect("ready serializes")
    }

    fn send(&mut self, line: &str) -> String {
        let cancel = CancelToken::new();
        let response = pg_service::handle_line(
            self.0,
            line,
            &CallCtx {
                cancel: &cancel,
                marks: Some(&self.1),
            },
        );
        serde_json::to_string(&response).expect("a response serializes")
    }
}
