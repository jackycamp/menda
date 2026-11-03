//! One bounded log page and the identity of its latest requested source.
use crate::core::execution::LogStream;
use crate::ipc::Operation;

pub(super) const CHUNK_BYTES: u32 = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Request {
    pub(super) execution_id: String,
    pub(super) stream: LogStream,
    pub(super) offset: u64,
}
impl Request {
    pub(super) fn operation(&self) -> Operation {
        Operation::ReadLog {
            execution_id: self.execution_id.clone(),
            stream: self.stream,
            offset: self.offset,
            limit: CHUNK_BYTES,
        }
    }
}
#[derive(Debug)]
pub(super) struct Page {
    pub(super) execution_id: String,
    pub(super) stream: LogStream,
    pub(super) offset: u64,
    pub(super) next_offset: u64,
    pub(super) text: String,
}
#[derive(Debug, Default)]
pub(super) struct View {
    pending: Option<Request>,
    page: Option<Page>,
}
impl View {
    pub(super) fn requested(&mut self, request: Request) {
        self.pending = Some(request);
    }
    pub(super) fn accept(&mut self, selected_execution: Option<&str>, page: Page) -> bool {
        let identity = Request {
            execution_id: page.execution_id.clone(),
            stream: page.stream,
            offset: page.offset,
        };
        if self.pending.as_ref() != Some(&identity) {
            return false;
        }
        self.pending = None;
        if selected_execution != Some(page.execution_id.as_str())
            || page.next_offset < page.offset
            || page.next_offset - page.offset > u64::from(CHUNK_BYTES)
            || page.text.len() > CHUNK_BYTES as usize * 3
        {
            return false;
        }
        self.page = Some(page);
        true
    }
    pub(super) fn page(&self, execution_id: &str) -> Option<&Page> {
        self.page
            .as_ref()
            .filter(|page| page.execution_id == execution_id)
    }
    pub(super) fn stdout_offset(&self, execution_id: &str) -> u64 {
        self.page(execution_id)
            .filter(|page| page.stream == LogStream::Stdout)
            .map(|page| page.next_offset)
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(id: &str, stream: LogStream, offset: u64) -> Request {
        Request {
            execution_id: id.into(),
            stream,
            offset,
        }
    }
    fn page(id: &str, stream: LogStream, offset: u64, text: &str) -> Page {
        Page {
            execution_id: id.into(),
            stream,
            offset,
            next_offset: offset + text.len() as u64,
            text: text.into(),
        }
    }
    #[test]
    fn task_switches_and_late_replies_never_misattribute_a_log_page() {
        let mut view = View::default();
        view.requested(request("first", LogStream::Stdout, 0));
        assert!(view.accept(
            Some("first"),
            page("first", LogStream::Stdout, 0, "first log")
        ));
        assert!(
            view.page("second").is_none(),
            "switching tasks must hide the old source"
        );
        view.requested(request("first", LogStream::Stdout, 9));
        assert!(
            !view.accept(
                Some("second"),
                page("first", LogStream::Stdout, 9, "late first")
            ),
            "a reply after selection changed must be ignored"
        );
        view.requested(request("second", LogStream::Stdout, 0));
        assert!(!view.accept(
            Some("second"),
            page("first", LogStream::Stdout, 0, "stale first")
        ));
        assert!(view.accept(
            Some("second"),
            page("second", LogStream::Stdout, 0, "second log")
        ));
        assert!(view.page("first").is_none(), "only one page is retained");
        assert_eq!(
            view.page("second").expect("selected page").text,
            "second log"
        );
    }
    #[test]
    fn stdout_pagination_never_uses_stderr_or_another_execution_cursor() {
        let mut view = View::default();
        view.requested(request("first", LogStream::Stderr, 0));
        assert!(view.accept(
            Some("first"),
            page("first", LogStream::Stderr, 0, "stderr bytes")
        ));
        assert_eq!(
            view.stdout_offset("first"),
            0,
            "stderr cannot skip stdout evidence"
        );
        view.requested(request("first", LogStream::Stdout, 0));
        assert!(!view.accept(
            Some("first"),
            page("first", LogStream::Stderr, 0, "late stderr")
        ));
        assert!(view.accept(
            Some("first"),
            page("first", LogStream::Stdout, 0, "stdout bytes")
        ));
        assert_eq!(view.stdout_offset("first"), 12);
        assert_eq!(view.stdout_offset("second"), 0);
        view.requested(request("first", LogStream::Stdout, 12));
        assert!(!view.accept(
            Some("first"),
            page("first", LogStream::Stdout, 0, "old offset")
        ));
        assert!(view.accept(
            Some("first"),
            page("first", LogStream::Stdout, 12, "next page")
        ));
        assert_eq!(view.stdout_offset("first"), 21);
    }
}
