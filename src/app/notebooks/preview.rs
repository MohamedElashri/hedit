//! Notebook previews consume only embedded cell data.
use super::*;
use base64::Engine as _;
use egui_commonmark::pulldown_cmark::{Event, Tag, TagEnd};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer, PreparedMarkdown};
use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;

const MAX_PREVIEW_BYTES: usize = 4 * 1024 * 1024;
const MAX_DISPLAY_TEXT: usize = 16 * 1024;
const MAX_ITEMS: usize = 16;
const IMAGE_SIDE: u32 = 2048;

type PreviewKey = (DocumentRevision, usize);

#[derive(Default)]
pub(super) struct State {
    slots: [Slot; panes::MAX_GROUPS],
    markdown: CommonMarkCache,
}

#[derive(Default)]
struct Slot {
    visible: bool,
    ready: Option<(PreviewKey, Result<Preview, String>)>,
    running: Option<(PreviewKey, Receiver<Result<Preview, String>>)>,
}

impl State {
    pub(super) fn finish_frame(&mut self) {
        for slot in &mut self.slots {
            if std::mem::take(&mut slot.visible) {
                continue;
            }
            slot.ready = None;
            // A hidden pane releases completed work while retaining ownership
            // of a running worker until it returns.
            if slot.running.as_ref().is_some_and(|(_, reply)| {
                !matches!(reply.try_recv(), Err(mpsc::TryRecvError::Empty))
            }) {
                slot.running = None;
            }
        }
    }

    pub(super) fn retain(&mut self, open: &[Buffer]) {
        for slot in &mut self.slots {
            let current = |key: PreviewKey| {
                open.iter().any(|buffer| {
                    DocumentRevision(buffer.view.id, buffer.page.info.revision) == key.0
                })
            };
            if slot.ready.as_ref().is_some_and(|(key, _)| !current(*key)) {
                slot.ready = None;
            }
            if slot.running.as_ref().is_some_and(|(key, reply)| {
                !current(*key) && !matches!(reply.try_recv(), Err(mpsc::TryRecvError::Empty))
            }) {
                slot.running = None;
            }
        }
    }

    pub(super) fn source_edited(
        &mut self,
        before: DocumentRevision,
        revision: u64,
        edited_markdown: Option<usize>,
    ) {
        for slot in &mut self.slots {
            if let Some(((key, cell), _)) = &mut slot.ready {
                if *key == before && Some(*cell) != edited_markdown {
                    key.1 = revision;
                }
            }
        }
    }
}

#[derive(Default)]
struct Preview {
    markdown: Option<PreparedMarkdown>,
    items: Vec<Item>,
}

enum Item {
    Text(String),
    Image {
        label: String,
        rgba: Option<egui::ColorImage>,
        texture: Option<egui::TextureHandle>,
        _pixels: markdown::PixelReservation,
    },
}

#[derive(Deserialize)]
struct Output<'a> {
    #[serde(default)]
    output_type: String,
    #[serde(borrow)]
    text: Option<&'a RawValue>,
    #[serde(borrow)]
    traceback: Option<&'a RawValue>,
    #[serde(default)]
    evalue: Option<String>,
    #[serde(borrow)]
    data: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Mime<'a> {
    #[serde(rename = "text/plain", borrow)]
    text: Option<&'a RawValue>,
    #[serde(rename = "image/png", borrow)]
    png: Option<&'a RawValue>,
    #[serde(rename = "image/jpeg", borrow)]
    jpeg: Option<&'a RawValue>,
}

struct Multiline(String);

impl<'de> Deserialize<'de> for Multiline {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Text;
        impl<'de> Visitor<'de> for Text {
            type Value = Multiline;
            fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                out.write_str("a string or array of strings")
            }
            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Multiline, E> {
                Ok(Multiline(value.into()))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Multiline, A::Error> {
                let mut text = String::new();
                while let Some(line) = seq.next_element::<std::borrow::Cow<'_, str>>()? {
                    text.push_str(&line);
                }
                Ok(Multiline(text))
            }
        }
        deserializer.deserialize_any(Text)
    }
}

fn text(value: &RawValue) -> Result<String, String> {
    serde_json::from_str::<Multiline>(value.get())
        .map(|text| text.0)
        .map_err(|error| error.to_string())
}

struct PreviewList<'a> {
    items: Vec<&'a RawValue>,
    truncated: bool,
}

impl<'de> Deserialize<'de> for PreviewList<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct List;
        impl<'de> Visitor<'de> for List {
            type Value = PreviewList<'de>;
            fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                out.write_str("a notebook output array")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while items.len() < MAX_ITEMS {
                    let Some(value) = seq.next_element()? else {
                        break;
                    };
                    items.push(value);
                }
                let mut truncated = false;
                if items.len() == MAX_ITEMS {
                    while seq.next_element::<IgnoredAny>()?.is_some() {
                        truncated = true;
                    }
                }
                Ok(PreviewList { items, truncated })
            }
        }
        deserializer.deserialize_seq(List)
    }
}

fn display(value: String) -> Item {
    let end = value.floor_char_boundary(value.len().min(MAX_DISPLAY_TEXT));
    if value.len() > end {
        Item::Text(format!("{}\n…", &value[..end]))
    } else {
        Item::Text(value)
    }
}

fn bundle(
    value: &RawValue,
    label: &str,
    budget: &Arc<markdown::PixelBudget>,
) -> Result<Item, String> {
    let mime: Mime<'_> = serde_json::from_str(value.get()).map_err(|error| error.to_string())?;
    let mut image_error = None;
    for image in [mime.png, mime.jpeg].into_iter().flatten() {
        let result = (|| {
            let encoded = text(image)?;
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(encoded.split_ascii_whitespace().collect::<String>())
                .map_err(|error| error.to_string())?;
            let (image, reservation) =
                markdown::decode_image_with(&decoded, IMAGE_SIDE, |pixels| {
                    budget
                        .reserve(pixels)
                        .map_err(|_| markdown::PIXEL_LIMIT.to_owned())
                })?;
            Ok::<_, String>(Item::Image {
                label: label.to_owned(),
                rgba: Some(image),
                texture: None,
                _pixels: reservation,
            })
        })();
        match result {
            Ok(image) => return Ok(image),
            Err(error) => {
                image_error.get_or_insert(error);
            }
        }
    }
    mime.text
        .map(|value| text(value).map(display))
        .unwrap_or_else(|| {
            Ok(display(image_error.unwrap_or_else(|| {
                "Saved output format unavailable.".into()
            })))
        })
}

fn markdown_preview(source: &str) -> (PreparedMarkdown, Vec<String>) {
    let mut attachments = Vec::new();
    let mut links = Vec::new();
    let mut in_image = 0usize;
    let parsed = PreparedMarkdown::filtered(source, false, |event| match &event {
        Event::Start(Tag::Image { dest_url, .. }) => {
            in_image += 1;
            if let Some(name) = dest_url.strip_prefix("attachment:").and_then(|name| {
                percent_encoding::percent_decode_str(name)
                    .decode_utf8()
                    .ok()
            }) {
                if attachments.len() < MAX_ITEMS
                    && !attachments.iter().any(|entry| entry == name.as_ref())
                {
                    attachments.push(name.into_owned());
                }
            }
            None
        }
        Event::End(TagEnd::Image) => {
            in_image = in_image.saturating_sub(1);
            None
        }
        Event::Start(Tag::Link { dest_url, .. }) => {
            let allowed = in_image == 0
                && !dest_url.chars().any(char::is_control)
                && ["https://", "http://", "mailto:"]
                    .into_iter()
                    .any(|prefix| dest_url.starts_with(prefix));
            links.push(allowed);
            allowed.then_some(event)
        }
        Event::End(TagEnd::Link) => links.pop().unwrap_or(false).then_some(event),
        Event::InlineHtml(_) | Event::Html(_) => None,
        _ => Some(event),
    });
    (parsed, attachments)
}

struct Attachments<'a>(&'a [String]);

impl<'de> DeserializeSeed<'de> for Attachments<'_> {
    type Value = HashMap<String, &'de RawValue>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Attachments<'_> {
    type Value = HashMap<String, &'de RawValue>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a notebook attachment map")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut selected = HashMap::new();
        while let Some(name) = map.next_key::<String>()? {
            if self.0.contains(&name) {
                selected.insert(name, map.next_value()?);
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(selected)
    }
}

fn attachment_items(
    raw: &str,
    names: Vec<String>,
    budget: &Arc<markdown::PixelBudget>,
) -> Result<Vec<Item>, String> {
    let mut json = serde_json::Deserializer::from_str(raw);
    let attachments = Attachments(&names)
        .deserialize(&mut json)
        .map_err(|error| error.to_string())?;
    Ok(names
        .iter()
        .filter_map(|name| attachments.get(name).map(|data| (name, data)))
        .map(|(name, data)| {
            bundle(data, name, budget)
                .unwrap_or_else(|error| display(format!("Attachment unavailable: {error}")))
        })
        .collect())
}

impl HeditApp {
    pub(super) fn notebook_preview(
        &mut self,
        ui: &mut egui::Ui,
        key: DocumentRevision,
        pane: usize,
        cell_number: usize,
        cell: &notebook::Cell,
    ) {
        if cell.kind != Kind::Markdown && cell.outputs.is_none() {
            return;
        }
        egui::CollapsingHeader::new(if cell.kind == Kind::Markdown {
            "Rendered Markdown"
        } else {
            "Saved outputs"
        })
        .id_salt((
            "notebook-preview",
            key.0,
            cell_widget_key(cell, cell_number),
        ))
        .show(ui, |ui| {
            let selected = (key, cell_number);
            let State { slots, markdown } = &mut self.notebooks.preview;
            let preview = &mut slots[pane];
            preview.visible = true;
            if preview
                .ready
                .as_ref()
                .is_some_and(|(key, _)| *key != selected)
            {
                preview.ready = None;
            }
            if let Some((key, reply)) = &preview.running {
                let result = match reply.try_recv() {
                    Ok(result) => Some(result),
                    Err(mpsc::TryRecvError::Disconnected) => {
                        Some(Err("The notebook output reader stopped.".into()))
                    }
                    Err(mpsc::TryRecvError::Empty) => None,
                };
                if let Some(result) = result {
                    if *key == selected {
                        preview.ready = Some((selected, result));
                    }
                    preview.running = None;
                }
            }
            if let Some((_, result)) = &mut preview.ready {
                match result {
                    Err(error) => {
                        ui.label(error.as_str());
                    }
                    Ok(prepared) => {
                        egui::ScrollArea::vertical()
                            .id_salt(("notebook-output", key.0, cell_widget_key(cell, cell_number)))
                            .max_height(ui.available_height().max(80.0))
                            .show(ui, |ui| {
                                if let Some(prepared_markdown) = &prepared.markdown {
                                    CommonMarkViewer::new().show_prepared(
                                        ui,
                                        markdown,
                                        prepared_markdown,
                                    );
                                }
                                if prepared.markdown.is_none() && prepared.items.is_empty() {
                                    ui.label("No saved output");
                                }
                                for item in &mut prepared.items {
                                    match item {
                                        Item::Text(text) => {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(text.as_str()).monospace(),
                                                )
                                                .selectable(true),
                                            );
                                        }
                                        Item::Image {
                                            label,
                                            rgba,
                                            texture,
                                            ..
                                        } => {
                                            if let Some(rgba) = rgba.take() {
                                                *texture = Some(ui.ctx().load_texture(
                                                    label.as_str(),
                                                    rgba,
                                                    egui::TextureOptions::LINEAR,
                                                ));
                                            }
                                            if let Some(texture) = texture {
                                                ui.add(
                                                    egui::Image::new(&*texture)
                                                        .max_width(ui.available_width()),
                                                );
                                            }
                                        }
                                    }
                                }
                            });
                    }
                }
                return;
            }
            ui.spinner();
            if preview.running.is_some() {
                return;
            }
            let editor = self.workspace.editor.clone();
            let budget = self.markdown.pixels.clone();
            let cell = cell.clone();
            let wake = ui.ctx().clone();
            let (sender, reply) = mpsc::sync_channel(1);
            match thread::Builder::new()
                .name("hedit-notebook-preview".into())
                .spawn(move || {
                    let result = jobs::run(|| {
                        let read = |range: std::ops::Range<usize>| {
                            let doc = editor.get(key.0)?;
                            let mut doc = doc.lock().map_err(|error| error.to_string())?;
                            let range = range.start as u64..range.end as u64;
                            let Some(task) =
                                doc.notebook_range_task(range.clone(), MAX_PREVIEW_BYTES, key.1)?
                            else {
                                return doc.projection_text(range, MAX_PREVIEW_BYTES, key.1);
                            };
                            drop(doc);
                            hedit_core::backend::file(task).ok_or("SSH workspace unavailable.")?
                        };
                        let mut result = Preview::default();
                        if cell.kind == Kind::Markdown {
                            let end = cell.source.floor_char_boundary(
                                cell.source.len().min(notebook::MAX_SOURCE_BYTES),
                            );
                            let (parsed, names) = markdown_preview(&cell.source[..end]);
                            result.markdown = Some(parsed);
                            if let Some(range) = cell.attachments.filter(|_| !names.is_empty()) {
                                match read(range)
                                    .and_then(|raw| attachment_items(&raw, names, &budget))
                                {
                                    Ok(items) => result.items.extend(items),
                                    Err(error) => result
                                        .items
                                        .push(display(format!("Attachments unavailable: {error}"))),
                                }
                            }
                        }
                        if let Some(range) = cell.outputs {
                            let raw = read(range)?;
                            let outputs: PreviewList<'_> =
                                serde_json::from_str(&raw).map_err(|error| error.to_string())?;
                            for raw in outputs.items {
                                let item = output_item(raw, &budget);
                                result.items.push(item.unwrap_or_else(|error| {
                                    display(format!("Output unavailable: {error}"))
                                }));
                            }
                            if outputs.truncated {
                                result.items.push(display(
                                    "More outputs are available in JSON Source.".into(),
                                ));
                            }
                        }
                        Ok(result)
                    });
                    let _ = sender.send(result);
                    wake.request_repaint();
                }) {
                Ok(_) => preview.running = Some((selected, reply)),
                Err(error) => preview.ready = Some((selected, Err(error.to_string()))),
            }
        });
    }
}

fn output_item(raw: &RawValue, budget: &Arc<markdown::PixelBudget>) -> Result<Item, String> {
    let output: Output<'_> = serde_json::from_str(raw.get()).map_err(|error| error.to_string())?;
    if let Some(data) = output.data {
        return bundle(data, "Notebook output", budget);
    }
    if let Some(trace) = output.traceback {
        let lines: PreviewList<'_> =
            serde_json::from_str(trace.get()).map_err(|error| error.to_string())?;
        let mut lines_text = lines
            .items
            .into_iter()
            .map(text)
            .collect::<Result<Vec<_>, _>>()?
            .join("\n");
        if lines.truncated {
            lines_text.push_str("\n…");
        }
        return Ok(display(lines_text));
    }
    if let Some(stream) = output.text {
        return text(stream).map(display);
    }
    Ok(display(output.evalue.unwrap_or_else(|| {
        format!("Saved {} output", output.output_type)
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notebook_hidden_preview_releases_images_and_drains_late_results() {
        let mut state = State::default();
        let budget = Arc::new(markdown::PixelBudget::default());
        let key = (DocumentRevision(1, 0), 0);
        let image = || Item::Image {
            label: "plot".into(),
            rgba: None,
            texture: None,
            _pixels: budget.reserve(1).ok().unwrap(),
        };
        state.slots[0].ready = Some((
            key,
            Ok(Preview {
                markdown: None,
                items: vec![image()],
            }),
        ));
        state.slots[0].visible = true;
        state.finish_frame();
        assert!(state.slots[0].ready.is_some());
        state.finish_frame();
        assert!(state.slots[0].ready.is_none());

        let (send, reply) = mpsc::sync_channel(1);
        state.slots[0].running = Some((key, reply));
        state.finish_frame();
        assert!(state.slots[0].running.is_some());
        send.send(Ok(Preview {
            markdown: None,
            items: vec![image()],
        }))
        .ok()
        .unwrap();
        state.finish_frame();
        assert!(state.slots[0].running.is_none());
    }

    #[test]
    fn notebook_markdown_removes_unsafe_destinations_and_decodes_attachment_names() {
        let source = "![plot](attachment:my%20plot.png) ![network](https://example.invalid/a.png) \
                      [file](file:///tmp/demo) [remote](https://example.invalid/) <b>HTML</b>";
        let (parsed, attachments) = markdown_preview(source);
        assert_eq!(attachments, ["my plot.png"]);
        let mut destinations = Vec::new();
        for (event, _) in parsed.events() {
            match event {
                Event::Start(Tag::Image { .. }) | Event::InlineHtml(_) | Event::Html(_) => {
                    panic!("unsafe markdown event retained")
                }
                Event::Start(Tag::Link { dest_url, .. }) => destinations.push(dest_url.as_ref()),
                _ => {}
            }
        }
        assert_eq!(destinations, ["https://example.invalid/"]);
    }

    #[test]
    fn notebook_attachment_errors_preserve_other_referenced_attachments() {
        let raw = r#"{"missing-format":false,"note":{"text/plain":["one\n","two"]},"unused":{"text/plain":"hidden"}}"#;
        let budget = Arc::new(markdown::PixelBudget::default());
        let items =
            attachment_items(raw, vec!["missing-format".into(), "note".into()], &budget).unwrap();
        assert_eq!(items.len(), 2);
        assert!(
            matches!(&items[0], Item::Text(error) if error.starts_with("Attachment unavailable"))
        );
        assert!(matches!(&items[1], Item::Text(text) if text == "one\ntwo"));
    }

    #[test]
    fn notebook_preview_tries_a_valid_jpeg_when_the_png_is_invalid() {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode(&[0, 0, 0], 1, 1, image::ExtendedColorType::Rgb8)
            .unwrap();
        let bundle_json = serde_json::json!({
            "image/png": "!!!!",
            "image/jpeg": base64::engine::general_purpose::STANDARD.encode(bytes)
        })
        .to_string();
        let raw: &RawValue = serde_json::from_str(&bundle_json).unwrap();
        let budget = Arc::new(markdown::PixelBudget::default());
        assert!(
            matches!(bundle(raw, "plot", &budget), Ok(Item::Image { rgba: Some(image), .. }) if image.resolution() == [1, 1])
        );
    }

    #[test]
    fn notebook_preview_bounds_output_rows_and_keeps_good_items_after_invalid_ones() {
        let mut items = vec![
            "null".to_owned(),
            r#"{"output_type":"stream","text":["still ","readable"]}"#.into(),
        ];
        items.extend(std::iter::repeat_n("{}".into(), 64));
        let raw = format!("[{}]", items.join(","));
        let list: PreviewList<'_> = serde_json::from_str(&raw).unwrap();
        assert_eq!(list.items.len(), MAX_ITEMS);
        assert!(list.truncated);
        let budget = Arc::new(markdown::PixelBudget::default());
        assert!(output_item(list.items[0], &budget).is_err());
        assert!(
            matches!(output_item(list.items[1], &budget), Ok(Item::Text(text)) if text == "still readable")
        );
    }
}
