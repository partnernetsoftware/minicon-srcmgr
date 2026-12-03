//! The interface as one JSON document: what `control ui-snapshot` returns
//! (PRD 13, the 0.2.5 plan).
//!
//! The document is a rendering of the tree the frame already builds for the
//! native accessibility publisher ([`super::accessibility::build`]). There is
//! no second model of the interface: a node here is a node there, with the
//! same id, role, name, rectangle and flags.
//!
//! It is built on the UI thread from the `Workspace` the frame drew, so it is
//! the tree of a drawn frame and never a guess. Field names are static because
//! the schema is fixed; a value varies, a key does not.

use minicon_core::json::{self, JsonValue};

use super::accessibility::{self, Scene};
use super::{Surface, Workspace};

/// Matches `control::SCHEMA` in the CLI crate: every control document, from
/// the command line or from the window, carries the same string.
pub const SCHEMA: &str = "minicon-srcmgr.control/1";

/// The longest `text` published for one node. A diff panel can hold far more
/// than a reader wants; the cut is stated in the node rather than hidden.
const MAX_NODE_TEXT: usize = 4096;

/// What the snapshot needs to say where the window is. The product does not
/// read desktop geometry itself; the platform exposes the identity and the
/// scale, and a caller pairs them with the window list it already has.
pub struct Placement {
    /// The platform's handle for the window (`hwnd` on Windows), when known.
    pub native_identity: Option<i64>,
    /// The DPI scale factor: physical pixels per logical pixel. Node and
    /// surface rectangles are physical; a desktop tool measures logical.
    pub scale_factor: f64,
    /// Increments once per drawn frame that changed the tree.
    pub revision: u64,
    /// The workspace's own context: which form, if any, owns the keys.
    pub context: u64,
}

/// Renders the tree of the frame into the control document. `surface` is the
/// frame's own size and grid, so every rectangle is in client physical pixels.
pub fn render(workspace: &Workspace, surface: Surface, pending: usize, placement: &Placement) -> JsonValue {
    let scene: Scene = accessibility::build(workspace, surface, pending);
    let tree = &scene.tree;
    let nodes = tree
        .nodes
        .iter()
        .map(|node| {
            let bounds = JsonValue::Object(vec![
                ("x", node.bounds.x.into()),
                ("y", node.bounds.y.into()),
                ("width", node.bounds.width.into()),
                ("height", node.bounds.height.into()),
            ]);
            JsonValue::Object(vec![
                ("id", node.id.into()),
                ("parent", json::nullable(node.parent)),
                ("role", node.role.as_str().into()),
                ("name", node.name.clone().into()),
                ("text", clipped(&node.text)),
                ("bounds", bounds),
                ("editable", node.editable.into()),
                ("clickable", node.clickable.into()),
                ("focused", node.focused.into()),
                ("disabled", scene.disabled.contains(&node.id).into()),
            ])
        })
        .collect();
    JsonValue::Object(vec![
        ("schema", SCHEMA.into()),
        ("surface", JsonValue::Object(vec![
            ("width", surface.width.into()),
            ("height", surface.height.into()),
            ("scale_factor", json::decimal(placement.scale_factor)),
        ])),
        ("native_identity", json::nullable(placement.native_identity)),
        ("revision", placement.revision.into()),
        ("context", placement.context.into()),
        ("nodes", JsonValue::Array(nodes)),
    ])
}

/// Cuts a node's text at a character boundary and says so in the text itself.
fn clipped(text: &str) -> JsonValue {
    if text.len() <= MAX_NODE_TEXT {
        return text.into();
    }
    let mut end = MAX_NODE_TEXT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end]).into()
}

/// The longest request accepted: one verb, a few bytes. Anything longer is
/// refused before a byte of it is read.
pub const MAX_REQUEST_BYTES: usize = 64;

/// The longest answer sent. A tree with every panel full stays far below it.
pub const MAX_ANSWER_BYTES: usize = 1024 * 1024;

/// The verb the window answers. One, read-only; there is no write verb.
pub const VERB: &str = "ui-snapshot";

/// The local endpoint the window listens on while `gui --control` runs. The
/// name is fixed: one opted-in window per machine, and the platform's
/// first-instance rule refuses a second.
pub const ENDPOINT_NAME: &str = "minicon-srcmgr.ui-control";

/// Reads one length-framed request. `Err` carries the document to answer with.
pub fn read_request(bytes: &[u8]) -> Result<(), JsonValue> {
    if bytes.len() > MAX_REQUEST_BYTES {
        return Err(refusal("request too large"));
    }
    match std::str::from_utf8(bytes) {
        Ok(text) if text == VERB => Ok(()),
        Ok(_) => Err(refusal("unknown verb")),
        Err(_) => Err(refusal("request is not UTF-8")),
    }
}

/// Frames one answer for the endpoint.
pub fn frame(document: &JsonValue) -> Vec<u8> {
    let mut bytes = json::to_vec_pretty(document);
    bytes.push(b'\n');
    let mut framed = Vec::with_capacity(bytes.len() + 4);
    framed.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    framed.extend_from_slice(&bytes);
    framed
}

/// The error document every refusal shares.
pub fn refusal(reason: &str) -> JsonValue {
    JsonValue::Object(vec![
        ("schema", SCHEMA.into()),
        ("error", reason.into()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Snapshot;
    use crate::workspace::Effect;

    /// A welcome window: no repository, the Open and Create entry points.
    fn welcome() -> Workspace {
        Workspace::new(Snapshot::welcome())
    }

    fn placement() -> Placement {
        Placement { native_identity: Some(116458874), scale_factor: 1.5, revision: 7, context: 0 }
    }

    fn surface() -> Surface {
        Surface { width: 1040, height: 680, grid: crate::window::tests::GRID }
    }

    #[test]
    fn the_document_names_its_schema_surface_and_every_node() {
        let workspace = welcome();
        let document = render(&workspace, surface(), 0, &placement());
        let fields: Vec<(&str, &JsonValue)> = match &document {
            JsonValue::Object(fields) => fields.iter().map(|(k, v)| (*k, v)).collect(),
            _ => panic!("the document is an object"),
        };
        let names: Vec<&str> = fields.iter().map(|(k, _)| *k).collect();
        assert_eq!(names, ["schema", "surface", "native_identity", "revision", "context", "nodes"]);
        assert_eq!(fields[0].1, &SCHEMA.into());
        let size = fields[1].1;
        assert_eq!(field(size, "width"), &1040i64.into(), "the size is the frame's, in physical pixels");
        assert_eq!(field(size, "height"), &680i64.into());
        assert_eq!(field(size, "scale_factor"), &json::decimal(1.5));
        assert_eq!(fields[3].1, &7u64.into(), "the revision travels with the tree");
        assert_eq!(fields[4].1, &0u64.into(), "no form owns the keys on Welcome");
    }

    #[test]
    fn a_request_is_the_verb_alone_and_anything_else_is_refused_unread() {
        assert_eq!(read_request(VERB.as_bytes()), Ok(()));
        for (bytes, reason) in [
            (b"ui-snapshot\n".to_vec(), "unknown verb"),
            (b"".to_vec(), "unknown verb"),
            (b"execute-plan".to_vec(), "unknown verb"),
            (vec![0xff, 0xfe], "request is not UTF-8"),
        ] {
            let refused = read_request(&bytes).expect_err("refused");
            assert_eq!(refused, refusal(reason), "{bytes:?}");
        }
        let oversized = vec![b'x'; MAX_REQUEST_BYTES + 1];
        assert_eq!(read_request(&oversized), Err(refusal("request too large")), "the length is checked before the bytes are read");
    }

    #[test]
    fn an_answer_is_length_framed_and_the_document_round_trips() {
        let document = render(&welcome(), surface(), 0, &placement());
        let framed = frame(&document);
        let length = u32::from_le_bytes(framed[..4].try_into().expect("four bytes")) as usize;
        assert_eq!(length, framed.len() - 4, "the length counts the document, not the prefix");
        assert!(framed.ends_with(b"}\n"));
        assert!(length < MAX_ANSWER_BYTES, "a welcome tree fits the cap: {length}");
    }

    #[test]
    fn a_node_is_the_accessibility_node_with_the_same_id_and_role() {
        let workspace = welcome();
        let surface = surface();
        let document = render(&workspace, surface, 0, &placement());
        let scene = accessibility::build(&workspace, surface, 0);
        let nodes = field(&document, "nodes");
        let JsonValue::Array(nodes) = nodes else { panic!("nodes is an array: {nodes:?}") };
        assert_eq!(nodes.len(), scene.tree.nodes.len(), "every accessibility node is published, none added");
        for (published, node) in nodes.iter().zip(&scene.tree.nodes) {
            assert_eq!(field(published, "id"), &node.id.into());
            assert_eq!(field(published, "role"), &node.role.as_str().into());
            assert_eq!(field(published, "name"), &node.name.clone().into());
            assert_eq!(field(published, "clickable"), &node.clickable.into());
            assert_eq!(field(published, "editable"), &node.editable.into());
        }
    }

    /// The value of one object field, by name.
    fn field<'a>(value: &'a JsonValue, key: &str) -> &'a JsonValue {
        let JsonValue::Object(fields) = value else { panic!("not an object: {value:?}") };
        &fields.iter().find(|(name, _)| *name == key).expect(key).1
    }

    #[test]
    fn a_form_takes_the_context_and_its_field_is_editable() {
        let mut workspace = welcome();
        let _ = workspace.request_create();
        let context = workspace.accessibility_context();
        let placement = Placement { native_identity: None, scale_factor: 1.0, revision: 1, context };
        let document = render(&workspace, surface(), 0, &placement);
        let text = json::to_vec(&document);
        let text = String::from_utf8(text).expect("utf-8");
        assert!(context != 0, "a form owns the keys");
        assert!(text.contains("\"editable\":true"), "the create form has an editable field: {text}");
    }

    #[test]
    fn a_long_text_is_cut_at_a_character_boundary_and_says_so() {
        // Three-byte characters: a cut on a byte that is not a boundary would
        // panic, and the document must stay valid UTF-8 through the ellipsis.
        let text = "中".repeat(MAX_NODE_TEXT / 3 + 10);
        let cut = clipped(&text);
        let JsonValue::String(cut) = cut else { panic!("text stays a string") };
        assert!(cut.ends_with('…'), "the cut is stated in the text");
        assert!(cut.chars().count() <= MAX_NODE_TEXT / 3 + 1);
        let short = clipped("short");
        assert_eq!(short, "short".into(), "a short text is not touched");
    }

    #[test]
    fn nothing_in_the_render_writes_to_the_workspace() {
        let mut workspace = welcome();
        let before = format!("{:?}", workspace.snapshot().head);
        let _ = render(&workspace, surface(), 3, &placement());
        assert_eq!(before, format!("{:?}", workspace.snapshot().head));
        assert_eq!(workspace.key(crate::workspace::Key::Escape), Effect::Nothing);
    }
}
