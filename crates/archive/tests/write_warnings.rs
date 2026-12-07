use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use spectators_archive::{Archive, Options};
use tracing::{span, Event, Level, Metadata, Subscriber};

type Fields = Vec<(String, String)>;

struct Warnings(Arc<Mutex<Vec<Fields>>>);

impl Subscriber for Warnings {
    fn enabled(&self, meta: &Metadata<'_>) -> bool {
        *meta.level() == Level::WARN
    }
    fn event(&self, event: &Event<'_>) {
        let mut fields = Vec::new();
        event.record(&mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| {
            fields.push((field.name().to_owned(), format!("{value:?}")));
        });
        self.0.lock().unwrap().push(fields);
    }
    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }
    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn enter(&self, _: &span::Id) {}
    fn exit(&self, _: &span::Id) {}
}

#[test]
fn repeated_failures_emit_one_region_and_byte_summary() {
    // A dedicated test executable isolates the writer thread's global subscriber.
    let events = Arc::default();
    tracing::subscriber::set_global_default(Warnings(Arc::clone(&events))).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let opts = Options { sync: false, flush_bytes: usize::MAX, flush_interval: Duration::from_secs(60), ..Options::default() };
    let archive = Archive::open(tmp.path(), opts).unwrap();
    let dim = archive.dimension("w", "d").unwrap();
    for rx in 0..3 {
        fs::create_dir(tmp.path().join(format!("w/d/r.{rx}.0.spr"))).unwrap();
        dim.put(rx * 32, 0, "base".into(), Bytes::new(), 1, 1);
    }
    let error = archive.flush().unwrap_err().to_string();
    assert!(archive.flush().is_err());
    let events = events.lock().unwrap().clone();
    assert_eq!(events.len(), 1);
    assert!(events[0].contains(&("failed_regions".into(), "3".into())));
    assert!(events[0].contains(&("failed_bytes".into(), "12".into())));
    assert!(events[0].contains(&("error".into(), error)));
}
