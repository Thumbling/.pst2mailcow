//! MIME, iCalendar and vCard rendering.

pub mod ical;
pub mod mime;
pub mod vcard;

use p2m_core::domain::{Fidelity, ItemKind, MapiItem, Rendered};
use p2m_core::engine::Renderer;
use p2m_core::error::Result;

/// Default renderer used by CLI and GUI.
pub struct StandardRenderer;

impl Renderer for StandardRenderer {
    fn render(&self, item: &MapiItem, kind: ItemKind) -> Result<Rendered> {
        let mut rendered = match kind {
            ItemKind::Mail => mime::render_message(item),
            ItemKind::Appointment => ical::render_appointment(item),
            ItemKind::Contact | ItemKind::DistributionList => vcard::render_contact(item, kind),
            ItemKind::Task | ItemKind::Note | ItemKind::Unknown => Ok(Rendered {
                bytes: Vec::new(),
                content_type: "application/octet-stream".to_string(),
                fidelity: Fidelity::Unsupported,
                warnings: vec![format!(
                    "Elementtyp {} wird in v1 nicht importiert",
                    kind.as_str()
                )],
                resource_name: None,
            }),
        }?;
        if !item.warnings.is_empty() {
            rendered.warnings.splice(0..0, item.warnings.clone());
        }
        Ok(rendered)
    }
}
