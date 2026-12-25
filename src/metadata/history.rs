//! Application-supplied XMP resource events.
use super::{Document, Namespace, Timestamp, Write, XmpWriter, invalid, io, schema};

/// One entry in the ordered `xmpMM:History` sequence.
/// Supply the actual action and local time. Yuba does not infer events from dates.
#[derive(Clone, Debug)]
pub struct XmpEvent {
    /// Nonempty action name, for example `saved` or `converted`.
    pub action: String,
    /// Time of this action, including its original UTC offset.
    pub when: Timestamp,
    /// Instance identifier at the time of the action.
    pub instance_id: Option<String>,
    /// Application that performed the action.
    pub software_agent: Option<String>,
    /// Additional details about the action.
    pub parameters: Option<String>,
    /// Semicolon-separated list of changed parts. Unsupported for checked
    /// PDF/A-1 through PDF/A-3 output.
    pub changed: Option<String>,
}

impl XmpEvent {
    /// Create a history entry with only the action and timestamp.
    pub fn new(action: impl Into<String>, when: Timestamp) -> Self {
        Self {
            action: action.into(),
            when,
            instance_id: None,
            software_agent: None,
            parameters: None,
            changed: None,
        }
    }
}

impl<W: Write> Document<W> {
    /// Append a document history entry, in caller order, until finalization.
    /// Requires XMP. Invalid entries leave the document unchanged.
    /// Keeps event fields in memory until the XMP packet is built. No page
    /// data or earlier PDF versions are stored with the event.
    ///
    /// ```
    /// # fn main() -> std::io::Result<()> {
    /// use yuba::{Document, XmpEvent};
    /// let mut doc = Document::new(Vec::new())?;
    /// doc.start_page(200., 300.)?.finish()?;
    /// let mut event = XmpEvent::new("converted", "2026-12-25T13:00:00+09:00".parse()?);
    /// event.software_agent = Some("Report Builder".into());
    /// doc.add_xmp_event(event)?;
    /// let pdf = doc.finish()?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn add_xmp_event(&mut self, event: XmpEvent) -> io::Result<()> {
        if event.action.trim().is_empty() {
            return Err(invalid("empty XMP event action"));
        }
        // Earlier archival profiles use the older ResourceEvent type.
        // An extension property cannot add a member to this structured type.
        if event.changed.is_some() && self.archival && self.version().0 == 1 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "stEvt:changed is unsupported for PDF/A-1 through PDF/A-3",
            ));
        }
        schema::validate_text(&event.action)?;
        for value in [
            &event.instance_id,
            &event.software_agent,
            &event.parameters,
            &event.changed,
        ]
        .into_iter()
        .flatten()
        {
            schema::validate_text(value)?;
        }
        self.properties
            .get_or_insert_with(Default::default)
            .events
            .push(event);
        Ok(())
    }
}

pub(super) fn write(xmp: &mut XmpWriter<'_>, events: &[XmpEvent]) {
    if events.is_empty() {
        return;
    }
    let mut history = xmp.history();
    for event in events {
        let mut item = history.add_event();
        // Write custom actions as escaped text. Preserve negative sub-hour offsets.
        item.element("action", Namespace::XmpResourceEvent)
            .value(event.action.as_str());
        item.element("when", Namespace::XmpResourceEvent)
            .value(event.when.to_string().as_str());
        if let Some(id) = &event.instance_id {
            item.instance_id(id);
        }
        if let Some(agent) = &event.software_agent {
            item.software_agent(agent);
        }
        if let Some(params) = &event.parameters {
            item.parameters(params);
        }
        if let Some(parts) = &event.changed {
            item.changed(parts);
        }
    }
}
