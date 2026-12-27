//! Browser-independent implementation of Grayjay's `DOMParser` package.
//!
//! Grayjay's Android host installs this package as global `domParser` and parses
//! HTML with jsoup. The pinned implementation is
//! <https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/app/src/main/java/com/futo/platformplayer/engine/packages/PackageDOMParser.kt>.
//! It exposes `parseFromString` and a small `DOMNode` API, rather than a browser
//! `Document` implementation. This module keeps that boundary: parsing and CSS
//! selection use `dom_query` in-process, with no browser, network, file access,
//! mutation, or script evaluation.

use std::rc::Rc;

use cssparser::{Parser, ParserInput, ToCss};
use dom_query::{Document, Matcher, NodeData, NodeId, NodeRef};
use icu_casemap::CaseMapper;
use rquickjs::{Array, Ctx, Error, Function, Object, Result, Value, object::Accessor};
use selectors::{
    Element, OpaqueElement,
    attr::{AttrSelectorOperation, AttrSelectorOperator, CaseSensitivity, NamespaceConstraint},
    bloom::BloomFilter,
    context::{MatchingContext, SelectorCaches},
    matching::ElementSelectorFlags,
    parser::SelectorImpl,
};

mod cdata;

// dom_query's matcher follows the Element relationships supplied to it. Keep
// those relationships inside the query receiver without changing the DOM.
#[derive(Clone, Copy, Debug)]
struct ScopedElement<'a> {
    node: NodeRef<'a>,
    receiver: NodeId,
}

impl<'a> ScopedElement<'a> {
    fn related(self, node: Option<NodeRef<'a>>) -> Option<Self> {
        node.map(|node| ScopedElement {
            node,
            receiver: self.receiver,
        })
    }
}

impl<'a> Element for ScopedElement<'a> {
    type Impl = <NodeRef<'a> as Element>::Impl;

    fn parent_element(&self) -> Option<Self> {
        if self.node.id == self.receiver {
            return None;
        }
        self.related(self.node.parent_element())
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        if self.node.id == self.receiver {
            return None;
        }
        self.related(self.node.prev_sibling_element())
    }

    fn next_sibling_element(&self) -> Option<Self> {
        if self.node.id == self.receiver {
            return None;
        }
        self.related(self.node.next_sibling_element())
    }

    fn first_element_child(&self) -> Option<Self> {
        self.related(self.node.first_element_child())
    }

    fn opaque(&self) -> OpaqueElement {
        self.node.opaque()
    }

    fn parent_node_is_shadow_root(&self) -> bool {
        false
    }

    fn containing_shadow_host(&self) -> Option<Self> {
        None
    }

    fn is_pseudo_element(&self) -> bool {
        false
    }

    fn is_html_element_in_html_document(&self) -> bool {
        self.node.is_html_element_in_html_document()
    }

    fn has_local_name(&self, name: &<Self::Impl as SelectorImpl>::BorrowedLocalName) -> bool {
        self.node.has_local_name(name)
    }

    fn has_namespace(&self, ns: &<Self::Impl as SelectorImpl>::BorrowedNamespaceUrl) -> bool {
        self.node.has_namespace(ns)
    }

    fn is_same_type(&self, other: &Self) -> bool {
        self.node.is_same_type(&other.node)
    }

    fn attr_matches(
        &self,
        ns: &NamespaceConstraint<&<Self::Impl as SelectorImpl>::NamespaceUrl>,
        name: &<Self::Impl as SelectorImpl>::LocalName,
        operation: &AttrSelectorOperation<&<Self::Impl as SelectorImpl>::AttrValue>,
    ) -> bool {
        let AttrSelectorOperation::WithValue {
            operator, value, ..
        } = operation
        else {
            return self.node.attr_matches(ns, name, operation);
        };
        use AttrSelectorOperator::{Equal, Prefix, Substring, Suffix};
        if !matches!(operator, Equal | Prefix | Substring | Suffix) {
            return self.node.attr_matches(ns, name, operation);
        }

        self.node.query_or(false, |node| {
            let NodeData::Element(element) = &node.data else {
                return false;
            };
            element.attrs.iter().any(|attr| {
                if matches!(ns, NamespaceConstraint::Specific(url) if **url != attr.name.ns)
                    || attr.name.local != **name
                {
                    return false;
                }
                let text: &str = &attr.value;
                let value = value.as_ref();
                match operator {
                    Equal => {
                        // jsoup normalizes the selector operand and trims the attribute value.
                        let text = text.trim_matches(|c| c <= '\u{20}');
                        let value = value.trim_matches(|c| c <= '\u{20}');
                        if value.is_ascii() {
                            java_eq_ignore_case(text, value)
                        } else {
                            java_eq_ignore_case(text, &value.to_lowercase())
                        }
                    }
                    _ if text.is_ascii() && value.is_ascii() => {
                        operator.eval_str(text, value, CaseSensitivity::AsciiCaseInsensitive)
                    }
                    _ => operator.eval_str(
                        &text.to_lowercase(),
                        &value.to_lowercase(),
                        CaseSensitivity::CaseSensitive,
                    ),
                }
            })
        })
    }

    fn match_non_ts_pseudo_class(
        &self,
        pseudo: &<Self::Impl as SelectorImpl>::NonTSPseudoClass,
        context: &mut MatchingContext<Self::Impl>,
    ) -> bool {
        // dom_query keeps its parsed pseudo-class type private. Its CSS form
        // preserves the string argument, including quotes and escape sequences.
        let serialized = pseudo.to_css_string();
        if let Some(argument) = serialized
            .strip_prefix(":contains(")
            .and_then(|value| value.strip_suffix(')'))
        {
            let mut input = ParserInput::new(argument);
            let mut parser = Parser::new(&mut input);
            if let Ok(needle) = parser.expect_string_cloned()
                && parser.is_exhausted()
            {
                let mut normalized = String::new();
                append_normalized_text(&mut normalized, &needle, true);
                return visible_text(self.node)
                    .to_lowercase()
                    .contains(&normalized.to_lowercase());
            }
        }
        self.node.match_non_ts_pseudo_class(pseudo, context)
    }

    fn match_pseudo_element(
        &self,
        pseudo: &<Self::Impl as SelectorImpl>::PseudoElement,
        context: &mut MatchingContext<Self::Impl>,
    ) -> bool {
        self.node.match_pseudo_element(pseudo, context)
    }

    fn apply_selector_flags(&self, flags: ElementSelectorFlags) {
        self.node.apply_selector_flags(flags);
    }

    fn is_link(&self) -> bool {
        self.node.is_link()
    }

    fn is_html_slot_element(&self) -> bool {
        self.node.is_html_slot_element()
    }

    fn has_id(
        &self,
        name: &<Self::Impl as SelectorImpl>::Identifier,
        case: CaseSensitivity,
    ) -> bool {
        self.node.has_id(name, case)
    }

    fn has_class(
        &self,
        name: &<Self::Impl as SelectorImpl>::LocalName,
        _case: CaseSensitivity,
    ) -> bool {
        node_has_class(self.node, name)
    }

    fn has_custom_state(&self, name: &<Self::Impl as SelectorImpl>::Identifier) -> bool {
        self.node.has_custom_state(name)
    }

    fn imported_part(
        &self,
        name: &<Self::Impl as SelectorImpl>::Identifier,
    ) -> Option<<Self::Impl as SelectorImpl>::Identifier> {
        self.node.imported_part(name)
    }

    fn is_part(&self, name: &<Self::Impl as SelectorImpl>::Identifier) -> bool {
        self.node.is_part(name)
    }

    fn is_empty(&self) -> bool {
        Element::is_empty(&self.node)
    }

    fn is_root(&self) -> bool {
        let tree = self.node.tree;
        if self.receiver == tree.root_id() {
            return tree
                .root()
                .first_element_child()
                .is_some_and(|root| root.id == self.node.id);
        }
        self.node.id == self.receiver
    }

    fn add_element_unique_hashes(&self, filter: &mut BloomFilter) -> bool {
        self.node.add_element_unique_hashes(filter)
    }
}

#[derive(Clone)]
struct DomNode {
    document: Rc<ParsedDocument>,
    node_id: NodeId,
}

struct ParsedDocument {
    dom: Document,
    cdata: cdata::CdataSpans,
}

impl DomNode {
    fn root(html: String) -> Self {
        let (dom, cdata) = cdata::parse(html);
        // html5ever stores template children in detached fragments. Move them
        // once, keeping node IDs (including CDATA spans) and parent links intact.
        let mut pending = vec![dom.root()];
        while let Some(node) = pending.pop() {
            let fragment = node.element_ref().and_then(|el| el.template_contents);
            if let Some(id) = fragment {
                for child in NodeRef::new(id, &dom.tree).children() {
                    child.remove_from_parent();
                    node.append_child(&child.id);
                }
            }
            pending.extend(node.children_it(false));
        }
        let node_id = dom.root().id;
        let document = Rc::new(ParsedDocument { dom, cdata });
        Self { document, node_id }
    }

    fn reference(&self) -> NodeRef<'_> {
        NodeRef::new(self.node_id, &self.document.dom.tree)
    }

    fn node_type(&self) -> String {
        self.reference()
            .node_name()
            .map(|name| name.to_string())
            .unwrap_or_else(|| "#root".to_owned())
    }

    fn tag_name(&self) -> String {
        self.node_type().to_uppercase()
    }

    fn text(&self) -> String {
        visible_text(self.reference())
    }

    fn data(&self) -> String {
        let root = self.reference();
        std::iter::once(root)
            .chain(root.descendants_it())
            .filter_map(|node| {
                node.query(|inner| match &inner.data {
                    NodeData::Comment { contents } => contents.to_string(),
                    NodeData::Text { contents } if node.parent().is_some_and(is_raw_data) => {
                        contents.to_string()
                    }
                    NodeData::Text { contents } => self
                        .document
                        .cdata
                        .get(&node.id)
                        .into_iter()
                        .flatten()
                        .filter_map(|span| contents.get(span.clone()))
                        .collect(),
                    _ => String::new(),
                })
            })
            .collect()
    }

    fn descendants_including_self(&self) -> Vec<Self> {
        let node = self.reference();
        std::iter::once(node)
            .chain(node.descendants())
            .map(|node| Self {
                document: Rc::clone(&self.document),
                node_id: node.id,
            })
            .collect()
    }

    fn child_nodes(&self) -> Vec<Self> {
        self.reference()
            .children()
            .into_iter()
            .filter(|node| node.is_element())
            .map(|node| Self {
                document: Rc::clone(&self.document),
                node_id: node.id,
            })
            .collect()
    }

    fn parent(&self) -> Option<Self> {
        self.reference().parent().map(|node| Self {
            document: Rc::clone(&self.document),
            node_id: node.id,
        })
    }

    fn matching(&self, selector: &str) -> std::result::Result<Vec<Self>, Error> {
        let matcher = Matcher::new(selector).map_err(|error| {
            Error::new_from_js_message("CSS selector", "DOMNode", format!("{error:?}"))
        })?;
        let root = self.reference();
        let mut caches = SelectorCaches::default();
        Ok(std::iter::once(root)
            .chain(root.descendants_it())
            .filter(|node| node.is_element())
            .filter(|node| {
                let scoped = ScopedElement {
                    node: *node,
                    receiver: root.id,
                };
                matcher.match_element_with_caches(&scoped, &mut caches)
            })
            .map(|node| Self {
                document: Rc::clone(&self.document),
                node_id: node.id,
            })
            .collect())
    }

    fn attributes(&self) -> Vec<(String, String)> {
        self.reference()
            .attrs()
            .into_iter()
            .map(|attribute| {
                (
                    match &attribute.name.prefix {
                        Some(prefix) => format!("{}:{}", prefix, attribute.name.local),
                        None => attribute.name.local.to_string(),
                    },
                    attribute.value.to_string(),
                )
            })
            .collect()
    }

    fn get_attribute(&self, key: &str) -> String {
        let attributes = self.attributes();
        let value = attributes
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, value)| value.as_str())
            .unwrap_or_default();
        if !value.is_empty() || !key.starts_with("abs:") {
            return value.to_owned();
        }
        let Some((_, relative)) = attributes
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(&key[4..]))
        else {
            return String::new();
        };
        // The host parses without a source URL. Only an absolute <base href>
        // or an already-absolute attribute can resolve a relative reference.
        let parsed = url::Url::parse(relative).ok().or_else(|| {
            let base = self.document.dom.base_uri()?;
            url::Url::parse(base.as_ref()).ok()?.join(relative).ok()
        });
        parsed
            .filter(|url| matches!(url.scheme(), "http" | "https" | "ftp" | "file"))
            .map(|url| url.to_string())
            .unwrap_or_default()
    }

    fn with_id(&self, id: &str) -> Option<Self> {
        self.descendants_including_self()
            .into_iter()
            .find(|node| node.reference().has_attr("id") && node.get_attribute("id") == id)
    }

    fn with_class(&self, class_name: &str) -> Vec<Self> {
        self.descendants_including_self()
            .into_iter()
            .filter(|node| node_has_class(node.reference(), class_name))
            .collect()
    }

    fn with_tag_name(&self, tag_name: &str) -> Vec<Self> {
        self.descendants_including_self()
            .into_iter()
            .filter(|node| node.node_type().eq_ignore_ascii_case(tag_name))
            .collect()
    }

    fn with_name(&self, name: &str) -> Vec<Self> {
        let name = name.trim_matches(|c| c <= '\u{20}').to_lowercase();
        self.descendants_including_self()
            .into_iter()
            .filter(|node| {
                node.reference().attr("name").is_some_and(|value| {
                    java_eq_ignore_case(value.trim_matches(|c| c <= '\u{20}'), &name)
                })
            })
            .collect()
    }
}

fn append_normalized_text(text: &mut String, input: &str, preserve_leading: bool) {
    for character in input.chars() {
        if matches!(character, ' ' | '\t' | '\r' | '\n' | '\x0c' | '\u{00a0}') {
            if preserve_leading && text.is_empty() {
                text.push(' ');
            } else {
                append_separator(text);
            }
        } else if !matches!(character, '\u{200b}' | '\u{00ad}') {
            text.push(character);
        }
    }
}

fn visible_text(root: NodeRef<'_>) -> String {
    // jsoup's Element.text() separates block boundaries, preserves preformatted
    // text, and excludes raw element data. Traverse iteratively on host input.
    let mut text = String::new();
    let mut pending = vec![(root, false)];
    while let Some((node, closing)) = pending.pop() {
        let name = node
            .node_name()
            .map(|name| name.to_string())
            .unwrap_or_default();
        if closing {
            if is_block(node)
                && node
                    .next_sibling()
                    .is_some_and(|next| next.is_text() || (next.is_element() && !is_block(next)))
            {
                append_separator(&mut text);
            }
            continue;
        }
        if node.is_text() {
            let preserve = node.ancestors_it(Some(6)).any(|parent| {
                element_namespace(parent) == Some("http://www.w3.org/1999/xhtml")
                    && matches!(
                        node_name(parent).as_str(),
                        "pre" | "plaintext" | "title" | "textarea"
                    )
            });
            let value = node.text();
            if preserve {
                text.push_str(value.as_ref());
            } else {
                append_normalized_text(&mut text, value.as_ref(), false);
            }
            continue;
        }
        if node.is_element() {
            if is_block(node)
                || (name == "br" && element_namespace(node) == Some("http://www.w3.org/1999/xhtml"))
            {
                append_separator(&mut text);
            }
            // html5ever stores these raw data nodes as text; jsoup does not.
            if is_raw_data(node) {
                continue;
            }
            pending.push((node, true));
        }
        pending.extend(node.children_it(true).map(|child| (child, false)));
    }
    text.trim_matches(|character| character <= '\u{20}')
        .to_owned()
}

fn node_name(node: NodeRef<'_>) -> String {
    node.node_name()
        .map(|name| name.to_string())
        .unwrap_or_default()
}

fn append_separator(text: &mut String) {
    if !text.is_empty() && !text.ends_with(' ') {
        text.push(' ');
    }
}

// jsoup assigns data semantics by both HTML/SVG namespace and tag name.
fn is_raw_data(node: NodeRef<'_>) -> bool {
    node.query(|inner| match &inner.data {
        NodeData::Element(element) => {
            let name = element.name.local.as_ref();
            match element.name.ns.as_ref() {
                "http://www.w3.org/1999/xhtml" => matches!(
                    name,
                    "script" | "style" | "iframe" | "noembed" | "noframes" | "xmp"
                ),
                "http://www.w3.org/2000/svg" => name == "script",
                _ => false,
            }
        }
        _ => false,
    })
    .unwrap_or(false)
}

fn element_namespace(node: NodeRef<'_>) -> Option<&'static str> {
    node.query(|inner| match &inner.data {
        NodeData::Element(element) => match element.name.ns.as_ref() {
            "http://www.w3.org/1999/xhtml" => Some("http://www.w3.org/1999/xhtml"),
            "http://www.w3.org/2000/svg" => Some("http://www.w3.org/2000/svg"),
            "http://www.w3.org/1998/Math/MathML" => Some("http://www.w3.org/1998/Math/MathML"),
            _ => None,
        },
        _ => None,
    })
    .flatten()
}

fn java_eq_ignore_case(left: &str, right: &str) -> bool {
    if left.is_ascii() && right.is_ascii() {
        return left.eq_ignore_ascii_case(right);
    }
    // Java's comparison uses simple per-character mappings, so an expansion
    // such as sharp S to SS does not turn two different class names into a match.
    let mapper = CaseMapper::new();
    let fold = |c| mapper.simple_lowercase(mapper.simple_uppercase(c));
    left.chars().map(fold).eq(right.chars().map(fold))
}

fn node_has_class(node: NodeRef<'_>, class_name: &str) -> bool {
    !class_name.is_empty()
        && node.attr("class").is_some_and(|value| {
            java_eq_ignore_case(&value, class_name)
                || value
                    .split(is_java_whitespace)
                    .any(|class| java_eq_ignore_case(class, class_name))
        })
}

// Java Character.isWhitespace excludes non-breaking spaces and NEL.
fn is_java_whitespace(c: char) -> bool {
    matches!(c, '\u{001c}'..='\u{001f}')
        || (c.is_whitespace() && !matches!(c, '\u{0085}' | '\u{00a0}' | '\u{2007}' | '\u{202f}'))
}

fn is_block(node: NodeRef<'_>) -> bool {
    let name = node_name(node).to_ascii_lowercase();
    match element_namespace(node) {
        Some("http://www.w3.org/2000/svg") => {
            return matches!(name.as_str(), "svg" | "femerge" | "femergenode");
        }
        Some("http://www.w3.org/1998/Math/MathML") => return name == "math",
        Some("http://www.w3.org/1999/xhtml") => {}
        _ => return false,
    }
    is_html_block(&name)
}

// The HTML block inventory used by jsoup's text accumulator.
fn is_html_block(name: &str) -> bool {
    matches!(
        name,
        "html"
            | "head"
            | "body"
            | "frameset"
            | "script"
            | "noscript"
            | "style"
            | "meta"
            | "link"
            | "title"
            | "frame"
            | "noframes"
            | "section"
            | "nav"
            | "aside"
            | "hgroup"
            | "header"
            | "footer"
            | "p"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "pre"
            | "div"
            | "blockquote"
            | "hr"
            | "address"
            | "figure"
            | "figcaption"
            | "form"
            | "fieldset"
            | "button"
            | "ins"
            | "del"
            | "dl"
            | "dt"
            | "dd"
            | "li"
            | "table"
            | "caption"
            | "thead"
            | "tfoot"
            | "tbody"
            | "colgroup"
            | "col"
            | "tr"
            | "th"
            | "td"
            | "video"
            | "audio"
            | "canvas"
            | "details"
            | "menu"
            | "plaintext"
            | "template"
            | "article"
            | "main"
            | "svg"
            | "math"
            | "center"
            | "dir"
            | "applet"
            | "marquee"
            | "listing"
    )
}

fn class_names(node: &DomNode) -> Vec<String> {
    let mut classes = Vec::new();
    let attribute = node.get_attribute("class");
    let value = attribute.trim_matches(|c| c <= '\u{20}');
    for class in value.split(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')) {
        if class.is_empty() {
            continue;
        }
        if !classes.iter().any(|existing| existing == class) {
            classes.push(class.to_owned());
        }
    }
    classes
}

/// Install Grayjay's `domParser` global before a plugin script runs.
pub(crate) fn install<'js>(ctx: &Ctx<'js>) -> Result<()> {
    let parser = Object::new(ctx.clone())?;
    parser.set(
        "parseFromString",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, html: String| {
            make_node(&ctx, DomNode::root(html))
        })?,
    )?;
    ctx.globals().set("domParser", parser)
}

fn make_array<'js>(ctx: &Ctx<'js>, nodes: impl IntoIterator<Item = DomNode>) -> Result<Array<'js>> {
    let array = Array::new(ctx.clone())?;
    for (index, node) in nodes.into_iter().enumerate() {
        array.set(index, make_node(ctx, node)?)?;
    }
    Ok(array)
}

fn make_attributes<'js>(ctx: &Ctx<'js>, node: &DomNode) -> Result<Object<'js>> {
    let attributes = Object::new(ctx.clone())?;
    for (name, value) in node.attributes() {
        attributes.set(name, value)?;
    }
    Ok(attributes)
}

fn node_tree<'js>(ctx: &Ctx<'js>, node: DomNode) -> Result<Object<'js>> {
    let root = Object::new(ctx.clone())?;
    let mut pending = vec![(node, root.clone())];
    while let Some((node, object)) = pending.pop() {
        let children = Array::new(ctx.clone())?;
        for (index, child) in node.child_nodes().into_iter().enumerate() {
            let child_object = Object::new(ctx.clone())?;
            children.set(index, child_object.clone())?;
            pending.push((child, child_object));
        }
        object.set("children", children)?;
        object.set("name", node.node_type())?;
        object.set("value", node.text())?;
        object.set("attributes", make_attributes(ctx, &node)?)?;
    }
    Ok(root)
}

fn optional_node_value<'js>(ctx: &Ctx<'js>, node: Option<DomNode>) -> Result<Value<'js>> {
    match node {
        Some(node) => Ok(make_node(ctx, node)?.into_value()),
        None => Ok(Value::new_null(ctx.clone())),
    }
}

fn make_node<'js>(ctx: &Ctx<'js>, node: DomNode) -> Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;

    object.set("nodeType", node.node_type())?;
    let child_nodes = node.clone();
    object.prop(
        "childNodes",
        Accessor::from(move |ctx: Ctx<'js>| make_array(&ctx, child_nodes.child_nodes()))
            .enumerable(),
    )?;
    let first_child = node.clone();
    object.prop(
        "firstChild",
        Accessor::from(move |ctx: Ctx<'js>| {
            optional_node_value(&ctx, first_child.child_nodes().into_iter().next())
        })
        .enumerable(),
    )?;
    let last_child = node.clone();
    object.prop(
        "lastChild",
        Accessor::from(move |ctx: Ctx<'js>| {
            optional_node_value(&ctx, last_child.child_nodes().into_iter().last())
        })
        .enumerable(),
    )?;
    let parent_node = node.clone();
    object.prop(
        "parentNode",
        Accessor::from(move |ctx: Ctx<'js>| optional_node_value(&ctx, parent_node.parent()))
            .enumerable(),
    )?;
    let parent_element = node.clone();
    object.prop(
        "parentElement",
        Accessor::from(move |ctx: Ctx<'js>| optional_node_value(&ctx, parent_element.parent()))
            .enumerable(),
    )?;
    object.set("attributes", make_attributes(ctx, &node)?)?;
    let inner_html = node.clone();
    object.prop(
        "innerHTML",
        Accessor::from(move || inner_html.reference().inner_html().to_string()).enumerable(),
    )?;
    let outer_html = node.clone();
    object.prop(
        "outerHTML",
        Accessor::from(move || outer_html.reference().html().to_string()).enumerable(),
    )?;
    let text_content = node.clone();
    object.prop(
        "textContent",
        Accessor::from(move || text_content.text()).enumerable(),
    )?;
    object.set("tagName", node.tag_name())?;
    let node_text = node.clone();
    object.prop(
        "text",
        Accessor::from(move || {
            let text = node_text.text();
            if text.is_empty() {
                node_text.data()
            } else {
                text
            }
        })
        .enumerable(),
    )?;
    let node_data = node.clone();
    object.prop(
        "data",
        Accessor::from(move || node_data.data()).enumerable(),
    )?;
    object.set("classList", class_names(&node))?;
    object.set(
        "className",
        node.get_attribute("class").trim_matches(|c| c <= '\u{20}'),
    )?;

    let get_attribute = node.clone();
    object.set(
        "getAttribute",
        Function::new(ctx.clone(), move |key: String| {
            get_attribute.get_attribute(&key)
        })?,
    )?;
    let get_by_id = node.clone();
    object.set(
        "getElementById",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: String| {
            if id.is_empty() {
                return Err(Error::new_from_js_message(
                    "empty ID",
                    "DOMNode",
                    "ID must not be empty",
                ));
            }
            optional_node_value(&ctx, get_by_id.with_id(&id))
        })?,
    )?;
    let get_by_class = node.clone();
    object.set(
        "getElementsByClassName",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, class_name: String| {
            if class_name.is_empty() {
                return Err(Error::new_from_js_message(
                    "empty class",
                    "DOMNode",
                    "class name must not be empty",
                ));
            }
            make_array(&ctx, get_by_class.with_class(&class_name))
        })?,
    )?;
    let get_by_tag = node.clone();
    object.set(
        "getElementsByTagName",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, tag_name: String| {
            if tag_name.is_empty() {
                return Err(Error::new_from_js_message(
                    "empty tag",
                    "DOMNode",
                    "tag name must not be empty",
                ));
            }
            // jsoup validates before applying Java String.trim().
            let normalized = tag_name.trim_matches(|character| character <= '\u{20}');
            make_array(&ctx, get_by_tag.with_tag_name(normalized))
        })?,
    )?;
    let get_by_name = node.clone();
    object.set(
        "getElementsByName",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String| {
            make_array(&ctx, get_by_name.with_name(&name))
        })?,
    )?;
    let query_one = node.clone();
    object.set(
        "querySelector",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, selector: String| {
            optional_node_value(&ctx, query_one.matching(&selector)?.into_iter().next())
        })?,
    )?;
    let query_all = node.clone();
    object.set(
        "querySelectorAll",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, selector: String| {
            make_array(&ctx, query_all.matching(&selector)?)
        })?,
    )?;
    let tree = node.clone();
    object.set(
        "toNodeTree",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
            node_tree(&ctx, tree.clone())
        })?,
    )?;
    let tree_json = node.clone();
    object.set(
        "toNodeTreeJson",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
            let tree = node_tree(&ctx, tree_json.clone())?;
            ctx.json_stringify(tree)?.ok_or_else(|| {
                Error::new_into_js_message("DOMNode", "JSON", "node tree cannot serialize")
            })
        })?,
    )?;
    object.set("dispose", Function::new(ctx.clone(), || {})?)?;
    Ok(object)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::runtime::PluginRuntime;

    #[test]
    fn template_contents_share_the_normal_element_tree() {
        let mut plugin = PluginRuntime::load("templates", r#"
            source.enable = () => {};
            source.inspect = () => {
                const doc = domParser.parseFromString('<main><template><a href="/watch">Video</a><template><b>Next</b></template></template></main>');
                const node = doc.querySelector('template');
                return [node.innerHTML, node.outerHTML, node.childNodes.length,
                    node.querySelector('a').parentElement.tagName, doc.querySelectorAll('template b').length,
                    node.toNodeTree().children[1].children[0].value, node.querySelector('a').getAttribute('href')];
            };
        "#,&json!({})).unwrap();
        plugin.enable().unwrap();
        let value = plugin.call_source("inspect", &[]).unwrap();
        let contents = r#"<a href="/watch">Video</a><template><b>Next</b></template>"#;
        assert_eq!(
            plugin.value_to_json(&value).unwrap(),
            json!([
                contents,
                format!("<template>{contents}</template>"),
                2,
                "TEMPLATE",
                1,
                "Next",
                "/watch"
            ])
        );
    }

    #[test]
    fn contains_and_name_queries_match_normalized_unicode_text() {
        let mut plugin = PluginRuntime::load(
            "dom-normalized-selectors",
            r#"
                source.enable = function () {};
                source.inspect = function () {
                    const doc = domParser.parseFromString(
                        '<main><div id="target" name="  Ä  ">Hello&nbsp;<span>WÖRLD</span> &quot;Quoted&quot;' +
                        '<script>Hidden</script></div><div id="other">Other</div></main>'
                    );
                    return {
                        normalized: doc.querySelector('div:contains("hello   wörld")')?.getAttribute('id'),
                        escaped: doc.querySelector('div:contains(' + JSON.stringify('"quoted"') + ')')?.getAttribute('id'),
                        hidden: doc.querySelector('div:contains("hidden")') === null,
                        nested: doc.querySelector('div:not(:contains("HELLO"))')?.getAttribute('id'),
                        names: doc.getElementsByName('\t ä \n').map(node => node.getAttribute('id')),
                        absentName: doc.getElementsByName('').length
                    };
                };
            "#,
            &json!({}),
        )
        .unwrap();
        plugin.enable().unwrap();
        let result = plugin.call_source("inspect", &[]).unwrap();
        assert_eq!(
            plugin.value_to_json(&result).unwrap(),
            json!({
                "normalized": "target", "escaped": "target", "hidden": true, "nested": "other",
                "names": ["target"], "absentName": 0
            })
        );
    }

    #[test]
    fn selectors_and_class_list_follow_jsoup_case_and_whitespace_rules() {
        let mut plugin = PluginRuntime::load(
            "dom-selector-case",
            r#"
                source.enable = function () {};
                source.inspect = function () {
                    const doc = domParser.parseFromString(
                        '<!doctype html><div class="card\u000bÄ ß Σ\u2003İ card" ' +
                        'data-kind=" ViDeO " data-name="ÄBC" data-edge=" AbCd "></div>' +
                        '<div class="other" data-kind="audio"></div>'
                    );
                    const card = doc.querySelector('.card');
                    return {
                        equal: doc.querySelectorAll('[data-kind=VIDEO]').length,
                        unicodeEqual: doc.querySelectorAll('[data-name=äbc]').length,
                        wrong: doc.querySelectorAll('[data-kind=DOC]').length,
                        prefix: doc.querySelector('[data-edge^=" aB"]')?.tagName,
                        suffix: doc.querySelector('[data-edge$="cD "]')?.tagName,
                        substring: doc.querySelector('[data-name*="äB"]')?.tagName,
                        unicodeClass: doc.querySelector('.ä.ς.i')?.tagName,
                        namedClass: doc.getElementsByClassName('ä').length,
                        sharpS: doc.querySelector('.ẞ')?.tagName,
                        noExpansion: doc.querySelector('.SS') === null,
                        classes: card.classList
                    };
                };
            "#,
            &json!({}),
        )
        .unwrap();
        plugin.enable().unwrap();
        let result = plugin.call_source("inspect", &[]).unwrap();
        assert_eq!(
            plugin.value_to_json(&result).unwrap(),
            json!({
                "equal": 1, "unicodeEqual": 1, "wrong": 0, "prefix": "DIV", "suffix": "DIV",
                "substring": "DIV", "unicodeClass": "DIV", "namedClass": 1,
                "sharpS": "DIV", "noExpansion": true,
                "classes": ["card", "Ä", "ß", "Σ\u{2003}İ"]
            })
        );
    }

    #[test]
    fn selector_combinators_stay_inside_the_receiver() {
        let mut plugin = PluginRuntime::load(
            "dom-selector-scope",
            r#"
                source.enable = function () {};
                source.disable = function () {};
                source.inspect = function () {
                    const doc = domParser.parseFromString(
                        '<!doctype html><aside></aside><section class="card"><p class="tile\u2003Featured">One</p><p class="tile\u00a0featured">Two</p></section><footer></footer>'
                    );
                    const section = doc.querySelector('body > section');
                    const internal = section.querySelector('section > p + p');
                    return {
                        receiver: section.querySelector('section').tagName,
                        nestedRoot: section.querySelector(':root')?.tagName,
                        rootChildren: section.querySelectorAll(':root > p').length,
                        documentRoot: doc.querySelector(':root')?.tagName,
                        classSelector: doc.querySelector('.CARD')?.tagName,
                        nestedClass: section.querySelectorAll('p.FEATURED').map(p => p.textContent),
                        namedClass: section.getElementsByClassName('FEATURED').map(p => p.textContent),
                        ancestor: section.querySelector('body section') === null,
                        descendant: section.querySelectorAll('body > section > p').length,
                        sibling: section.querySelectorAll('aside + section, aside ~ section').length,
                        nested: section.querySelectorAll(':is(body p, aside + section)').length,
                        outsideHas: section.querySelector('section:has(+ footer)') === null,
                        insideHas: section.querySelector('section:has(> p)').tagName,
                        inside: internal.textContent,
                        insideParent: internal.parentNode.tagName,
                        originalParent: section.parentNode.tagName,
                        document: doc.querySelectorAll('body > section > p').length
                    };
                };
            "#,
            &json!({}),
        )
        .unwrap();
        plugin.enable().unwrap();
        let result = plugin.call_source("inspect", &[]).unwrap();
        assert_eq!(
            plugin.value_to_json(&result).unwrap(),
            json!({
                "receiver": "SECTION", "nestedRoot": "SECTION", "rootChildren": 2,
                "documentRoot": "HTML", "classSelector": "SECTION",
                "nestedClass": ["One"], "namedClass": ["One"], "ancestor": true, "descendant": 0,
                "sibling": 0, "nested": 0, "outsideHas": true, "insideHas": "SECTION",
                "inside": "Two", "insideParent": "SECTION", "originalParent": "BODY",
                "document": 2
            })
        );
    }

    #[test]
    fn parses_first_party_style_markup_and_exposes_grayjay_domnode_api() {
        let mut plugin = PluginRuntime::load(
            "dom-fixture",
            r#"
                source.enable = function () {};
                source.disable = function () {};
                source.inspect = function () {
                    const doc = domParser.parseFromString(`
                        <article id="feed" data-kind="video">
                          <div class="card featured" name="entry">
                            <a href="/watch?x=1&amp;y=2"><span>One</span> &amp; <b>Two</b></a>
                          </div>
                          <div class="card" name="entry"><a href="/second">Second</a>
                        </article>`);
                    const card = doc.querySelector('article#feed > div.card.featured');
                    const link = card.querySelector('a[href^="/watch"]');
                    const malformed = domParser.parseFromString('<ul><li>first<li data-x="&amp;">second</ul>');
                    return {
                        root: doc.nodeType,
                        selectorText: link.textContent,
                        href: link.getAttribute('href'),
                        missingAttribute: link.getAttribute('title'),
                        classes: card.classList.join(','),
                        className: card.className,
                        attributeKind: doc.querySelector('article').attributes['data-kind'],
                        named: doc.getElementsByName('entry').length,
                        cards: doc.getElementsByClassName('card').length,
                        anchors: doc.getElementsByTagName('A').length,
                        missingNode: doc.querySelector('.does-not-exist') === null,
                        missingNodes: doc.querySelectorAll('.does-not-exist').length,
                        parent: link.parentElement.tagName === 'DIV' && card.parentNode.tagName === 'ARTICLE',
                        first: card.firstChild.tagName,
                        children: card.childNodes.length,
                        outer: card.outerHTML.indexOf('featured') >= 0,
                        malformed: malformed.querySelectorAll('li').map(node => node.textContent + ':' + node.getAttribute('data-x')).join('|'),
                        tree: JSON.parse(card.toNodeTreeJson())
                    };
                };
            "#,
            &json!({}),
        )
        .expect("load DOM fixture");
        plugin.enable().expect("enable DOM fixture");
        let result = plugin.call_source("inspect", &[]).expect("inspect DOM");
        assert_eq!(
            plugin.value_to_json(&result).expect("serialize DOM result"),
            json!({
                "root": "#root",
                "selectorText": "One & Two",
                "href": "/watch?x=1&y=2",
                "missingAttribute": "",
                "classes": "card,featured",
                "className": "card featured",
                "attributeKind": "video",
                "named": 2,
                "cards": 2,
                "anchors": 2,
                "missingNode": true,
                "missingNodes": 0,
                "parent": true,
                "first": "A",
                "children": 1,
                "outer": true,
                "malformed": "first:|second:&",
                "tree": {
                    "children": [{
                        "children": [{
                            "children": [],
                            "name": "span",
                            "value": "One",
                            "attributes": {}
                        }, {
                            "children": [],
                            "name": "b",
                            "value": "Two",
                            "attributes": {}
                        }],
                        "name": "a",
                        "value": "One & Two",
                        "attributes": {"href": "/watch?x=1&y=2"}
                    }],
                    "name": "div",
                    "value": "One & Two",
                    "attributes": {"class": "card featured", "name": "entry"}
                }
            }),
        );
    }

    #[test]
    fn preserves_foreign_cdata_without_including_adjacent_ordinary_text() {
        let mut plugin = PluginRuntime::load(
            "dom-cdata",
            r#"
                source.enable = function () {};
                source.inspect = function () {
                    const doc = domParser.parseFromString(
                        '<main><svg>before<![CDATA[a<b]]>middle<![CDATA[&amp;]]>after' +
                        '<text>plain</text><text><![CDATA[δ]]></text><!--comment--></svg>' +
                        '<math><mi>ordinary<![CDATA[x&y]]>tail</mi></math>' +
                        '<p>&lt;![CDATA[escaped]]></p><script><![CDATA[literal]]></script></main>'
                    );
                    const svg = doc.querySelector('svg');
                    const math = doc.querySelector('math');
                    const script = doc.querySelector('script');
                    const unclosed = domParser.parseFromString('<svg>before<![CDATA[unclosed');
                    return {
                        svg: svg.data, math: math.data, ancestor: doc.querySelector('main').data,
                        plain: svg.querySelector('text').data,
                        escaped: doc.querySelector('p').data, script: script.data,
                        unclosed: unclosed.querySelector('svg').data,
                        visible: svg.textContent
                    };
                };
            "#,
            &json!({}),
        )
        .unwrap();
        plugin.enable().unwrap();
        let result = plugin.call_source("inspect", &[]).unwrap();
        assert_eq!(
            plugin.value_to_json(&result).unwrap(),
            json!({
                "svg": "a<b&amp;δcomment", "math": "x&y",
                "ancestor": "a<b&amp;δcommentx&y<![CDATA[literal]]>",
                "plain": "", "escaped": "", "script": "<![CDATA[literal]]>",
                "unclosed": "unclosed", "visible": "beforea<bmiddle&amp;afterplainδ"
            })
        );
    }

    #[test]
    fn keeps_script_data_separate_from_visible_text() {
        let mut plugin = PluginRuntime::load("dom-data", r#"
            source.enable = function () {};
            source.disable = function () {};
            source.inspect = function () {
                const doc = domParser.parseFromString('<section id="root">Hello<script type="application/json">{ "token": "a & b" }</script><style>.x { color: red; }</style><!--note--><span> world</span></section>');
                const root = doc.getElementById('root');
                const script = root.querySelector('script');
                return { content: root.textContent, text: root.text, data: root.data,
                    scriptContent: script.textContent, scriptText: script.text, scriptData: script.data,
                    ordinaryData: root.querySelector('span').data,
                    treeValue: root.toNodeTree().value };
            };
        "#, &json!({})).expect("load data fixture");
        plugin.enable().unwrap();
        let result = plugin.call_source("inspect", &[]).unwrap();
        assert_eq!(
            plugin.value_to_json(&result).unwrap(),
            json!({
                "content": "Hello world", "text": "Hello world",
                "data": "{ \"token\": \"a & b\" }.x { color: red; }note",
                "scriptContent": "", "scriptText": "{ \"token\": \"a & b\" }",
                "scriptData": "{ \"token\": \"a & b\" }", "ordinaryData": "", "treeValue": "Hello world"
            })
        );
    }

    #[test]
    fn matches_jsoup_raw_data_and_button_boundaries() {
        let mut plugin = PluginRuntime::load("raw-html", r#"
            source.enable = function () {};
            source.disable = function () {};
            source.inspect = function () {
                const names = ["iframe", "noembed", "noframes", "xmp"];
                return {
                    raw: names.map(name => {
                        const doc = domParser.parseFromString('<main><' + name + '>hidden &amp; raw</' + name + '>Visible</main>');
                        const element = doc.querySelector(name);
                        return {content: element.textContent, data: element.data, visible: doc.querySelector('main').textContent};
                    }),
                    button: domParser.parseFromString('<main><button>One</button>Two</main>').querySelector('main').textContent
                };
            };
        "#, &json!({})).unwrap();
        plugin.enable().unwrap();
        let result = plugin.call_source("inspect", &[]).unwrap();
        assert_eq!(
            plugin.value_to_json(&result).unwrap(),
            json!({
                "raw": [
                    {"content":"", "data":"hidden &amp; raw", "visible":"Visible"},
                    {"content":"", "data":"hidden &amp; raw", "visible":"Visible"},
                    {"content":"", "data":"hidden &amp; raw", "visible":"Visible"},
                    {"content":"", "data":"hidden &amp; raw", "visible":"Visible"}
                ],
                "button": "One Two"
            })
        );
    }

    #[test]
    fn distinguishes_svg_style_from_html_data_and_defers_subtree_properties() {
        let mut plugin = PluginRuntime::load("dom-foreign", r#"
            source.enable = function () {};
            source.disable = function () {};
            source.inspect = function () {
                const doc = domParser.parseFromString('<main><style>html-data</style><svg><style>visible</style><script>svg-data</script><text>ordinary</text></svg></main>');
                const styles = doc.getElementsByTagName('style');
                const svg = doc.querySelector('svg');
                const properties = ['innerHTML', 'outerHTML', 'textContent', 'text', 'data'];
                return {
                    htmlData: styles[0].data, htmlText: styles[0].textContent,
                    svgText: styles[1].textContent, svgStyleData: styles[1].data,
                    svgData: svg.data,
                    lazy: properties.every(name => typeof Object.getOwnPropertyDescriptor(svg, name).get === 'function'),
                    html: styles[1].innerHTML
                };
            };
        "#, &json!({})).unwrap();
        plugin.enable().unwrap();
        let result = plugin.call_source("inspect", &[]).unwrap();
        assert_eq!(
            plugin.value_to_json(&result).unwrap(),
            json!({
                "htmlData": "html-data", "htmlText": "", "svgText": "visible",
                "svgStyleData": "", "svgData": "svg-data", "lazy": true, "html": "visible"
            })
        );
    }

    #[test]
    fn respects_foreign_namespaces_and_java_class_whitespace() {
        let mut plugin = PluginRuntime::load("dom-namespaces", r#"
            source.enable = function () {};
            source.disable = function () {};
            source.inspect = function () {
                const doc = domParser.parseFromString('<main><svg><title>One  Two</title><text>Three</text><feMerge>Four</feMerge><text>Five</text></svg><div class="\u2003featured\u2003"></div><div class="card\u2003featured"></div><div class="card\u00a0featured"></div></main>');
                const svg = doc.querySelector('svg');
                const first = doc.querySelector('div');
                return { svg: svg.textContent, title: svg.querySelector('title').textContent,
                    className: first.className, matches: doc.getElementsByClassName('featured').length };
            };
        "#, &json!({})).unwrap();
        plugin.enable().unwrap();
        let result = plugin.call_source("inspect", &[]).unwrap();
        assert_eq!(
            plugin.value_to_json(&result).unwrap(),
            json!({
                "svg": "One TwoThree Four Five", "title": "One Two",
                "className": "\u{2003}featured\u{2003}", "matches": 2
            })
        );
    }

    #[test]
    fn resolves_absolute_attribute_urls_and_normalizes_name_queries() {
        let mut plugin = PluginRuntime::load("dom-urls", r##"
            source.enable = function () {};
            source.disable = function () {};
            source.inspect = function () {
                const doc = domParser.parseFromString('<html><head><base href="https://example.com/base/"></head><body><a href="https://example.com/x" name=" entry "></a><a href="../next"></a><a href="javascript:alert(1)"></a></body></html>');
                const links = doc.getElementsByTagName('a');
                const noBase = domParser.parseFromString('<a href="relative">x</a>').querySelector('a');
                return {absolute: links[0].getAttribute('abs:href'), relative: links[1].getAttribute('abs:href'),
                    unsupported: links[2].getAttribute('abs:href'), noBase: noBase.getAttribute('abs:href'),
                    names: doc.getElementsByName('  ENTRY\t').length};
            };
        "##, &json!({})).unwrap();
        plugin.enable().unwrap();
        let result = plugin.call_source("inspect", &[]).unwrap();
        assert_eq!(
            plugin.value_to_json(&result).unwrap(),
            json!({
                "absolute":"https://example.com/x", "relative":"https://example.com/next",
                "unsupported":"", "noBase":"", "names":1
            })
        );
    }

    #[test]
    fn preserves_foreign_attribute_prefixes_and_distinct_local_names() {
        let mut plugin = PluginRuntime::load("dom-qualified-attrs", r##"
            source.enable = function () {};
            source.disable = function () {};
            source.inspect = function () {
                const doc = domParser.parseFromString('<svg><use href="#plain" xlink:href="#icon" xml:lang="en"></use></svg>');
                const node = doc.querySelector('use');
                return {attrs: node.attributes, plain: node.getAttribute('href'),
                    qualified: node.getAttribute('xlink:href'),
                    treeAttrs: node.toNodeTree().attributes};
            };
        "##, &json!({})).unwrap();
        plugin.enable().unwrap();
        let result = plugin.call_source("inspect", &[]).unwrap();
        assert_eq!(
            plugin.value_to_json(&result).unwrap(),
            json!({
                "attrs": {"href":"#plain", "xlink:href":"#icon", "xml:lang":"en"},
                "plain":"#plain", "qualified":"#icon",
                "treeAttrs": {"href":"#plain", "xlink:href":"#icon", "xml:lang":"en"}
            })
        );
    }

    #[test]
    fn matches_jsoup_unicode_whitespace_and_tag_name_validation() {
        let mut plugin = PluginRuntime::load("dom-normalization", r#"
            source.enable = function () {};
            source.disable = function () {};
            source.inspect = function () {
                const doc = domParser.parseFromString('<main><div>1&#8239;000 &nbsp; next</div></main>');
                return {
                    text: doc.querySelector('div').textContent,
                    tags: doc.getElementsByTagName('  DIV\t').length,
                    emptyRejected: (() => { try { doc.getElementsByTagName(''); return false; } catch (_) { return true; } })(),
                    whitespaceOnly: doc.getElementsByTagName('  ').length
                };
            };
        "#, &json!({})).unwrap();
        plugin.enable().unwrap();
        let result = plugin.call_source("inspect", &[]).unwrap();
        assert_eq!(
            plugin.value_to_json(&result).unwrap(),
            json!({
                "text": "1\u{202f}000 next", "tags": 1, "emptyRejected": true, "whitespaceOnly": 0
            })
        );
    }

    #[test]
    fn matches_jsoup_separator_after_preformatted_blocks() {
        let mut plugin = PluginRuntime::load("dom-pre-separators", r#"
            source.enable = function () {};
            source.disable = function () {};
            source.inspect = function () {
                return ["\t", "\n", "\f", " "].map(separator =>
                    domParser.parseFromString('<main><pre>a' + separator + '</pre><span>b</span></main>')
                        .querySelector('main').textContent);
            };
        "#, &json!({})).unwrap();
        plugin.enable().unwrap();
        let result = plugin.call_source("inspect", &[]).unwrap();
        assert_eq!(
            plugin.value_to_json(&result).unwrap(),
            json!(["a\t b", "a\n b", "a\u{000c} b", "a b"])
        );
    }

    #[test]
    fn preserves_word_boundaries_preformatted_text_and_empty_attribute_queries() {
        let mut plugin = PluginRuntime::load("dom-text", r#"
            source.enable = function () {};
            source.disable = function () {};
            source.inspect = function () {
                const doc = domParser.parseFromString('<main><div>One</div>Two<br>Three<p>Four</p><span>Five</span><pre>  a  b\n c  </pre><i id="" name="" class="x x y">z</i></main>');
                return { visible: doc.querySelector('main').textContent,
                    pre: doc.querySelector('pre').textContent,
                    emptyIdRejected: (() => { try { doc.getElementById(''); return false; } catch (_) { return true; } })(),
                    emptyNames: doc.getElementsByName('').length,
                    classes: doc.querySelector('i').classList,
                    classCase: doc.getElementsByClassName('X').length,
                    upperAttribute: doc.querySelector('i').getAttribute('CLASS'),
                    invalidSelector: (() => { try { doc.querySelector('['); return false; } catch (_) { return true; } })() };
            };
        "#, &json!({})).expect("load text fixture");
        plugin.enable().unwrap();
        let result = plugin.call_source("inspect", &[]).unwrap();
        assert_eq!(
            plugin.value_to_json(&result).unwrap(),
            json!({
                "visible": "One Two Three Four Five   a  b\n c  z",
                "pre": "a  b\n c", "emptyIdRejected": true, "emptyNames": 1, "classes": ["x", "y"], "classCase": 1, "upperAttribute": "x x y", "invalidSelector": true
            })
        );
    }

    #[test]
    fn converts_deep_trees_without_recursing_on_the_host_stack() {
        let mut plugin = PluginRuntime::load("dom-depth", r#"
            source.enable = function () {};
            source.disable = function () {};
            source.inspect = function () {
                const doc = domParser.parseFromString('<section>' + '<div>'.repeat(1500) + 'x' + '</div>'.repeat(1500) + '</section>');
                let tree = doc.querySelector('section').toNodeTree();
                let depth = 0;
                while (tree) { depth++; tree = tree.children[0]; }
                return depth;
            };
        "#, &json!({})).expect("load deep tree fixture");
        plugin.enable().unwrap();
        let result = plugin.call_source("inspect", &[]).unwrap();
        assert_eq!(plugin.value_to_json(&result).unwrap(), json!(1501));
    }

    #[test]
    fn retains_nodes_and_their_native_methods_across_host_calls_and_gc() {
        let mut plugin = PluginRuntime::load(
            "dom-retention",
            r#"
                source.enable = function () {};
                source.disable = function () {};
                source.find = function () {
                    return domParser
                        .parseFromString('<section><a id="kept" href="/kept">Kept</a></section>')
                        .querySelector('#kept');
                };
            "#,
            &json!({}),
        )
        .expect("load DOM retention fixture");
        plugin.enable().expect("enable DOM retention fixture");
        let node = plugin
            .call_source("find", &[])
            .expect("return native DOM node");

        plugin.collect_garbage();
        let href = plugin
            .call_method(
                &node,
                "getAttribute",
                &[plugin.value_from_json(&json!("href")).unwrap()],
            )
            .expect("invoke retained node method after GC");
        assert_eq!(plugin.value_to_json(&href).unwrap(), json!("/kept"));

        drop(href);
        plugin.collect_garbage();
        let text = plugin
            .call_method(
                &node,
                "querySelector",
                &[plugin.value_from_json(&json!("#kept")).unwrap()],
            )
            .expect("query from retained node after GC");
        let contents = plugin
            .call_method(
                &text,
                "getAttribute",
                &[plugin.value_from_json(&json!("id")).unwrap()],
            )
            .expect("invoke child node method");
        assert_eq!(plugin.value_to_json(&contents).unwrap(), json!("kept"));
    }
}
