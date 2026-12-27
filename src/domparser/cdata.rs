//! Keep CDATA provenance that html5ever normally discards when emitting text.
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::BTreeMap,
    ops::Range,
};

use dom_query::{Document, NodeData, NodeId, NodeRef};
use html5ever::{
    Attribute, QualName, TokenizerResult,
    buffer_queue::BufferQueue,
    tendril::StrTendril,
    tokenizer::{Token, TokenSink, TokenSinkResult, Tokenizer},
    tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeBuilder, TreeBuilderOpts, TreeSink},
};

const OPEN: &str = "[CDATA[";

pub(super) type CdataSpans = BTreeMap<NodeId, Vec<Range<usize>>>;

pub(super) fn parse(html: String) -> (Document, CdataSpans) {
    if !html.contains("<![CDATA[") {
        return (Document::from(html), CdataSpans::new());
    }

    let input = BufferQueue::default();
    // The entire string is fed in one chunk so the markup callback can inspect
    // the rest of the section before the tokenizer consumes its opening marker.
    input.push_back(StrTendril::from(html));
    let tokenizer = Tokenizer::new(
        CdataTokens {
            input: &input,
            bytes_remaining: Cell::new(0),
            builder: TreeBuilder::new(
                CdataDocument::default(),
                TreeBuilderOpts {
                    scripting_enabled: false,
                    ..TreeBuilderOpts::default()
                },
            ),
        },
        Default::default(),
    );
    while !matches!(tokenizer.feed(&input), TokenizerResult::Done) {}
    tokenizer.end();
    tokenizer.sink.builder.sink.finish()
}

struct CdataTokens<'a> {
    input: &'a BufferQueue,
    bytes_remaining: Cell<usize>,
    builder: TreeBuilder<NodeId, CdataDocument>,
}

impl TokenSink for CdataTokens<'_> {
    type Handle = NodeId;

    fn process_token(&self, token: Token, line: u64) -> TokenSinkResult<NodeId> {
        let size = match &token {
            Token::CharacterTokens(text) => text.len(),
            Token::NullCharacterToken => 1,
            _ => 0,
        };
        let remaining = self.bytes_remaining.get();
        let from_cdata = size > 0 && size <= remaining;
        if size > 0 {
            self.bytes_remaining.set(remaining.saturating_sub(size));
        }
        self.builder.sink.recording.set(from_cdata);
        let result = self.builder.process_token(token, line);
        self.builder.sink.recording.set(false);
        result
    }

    fn end(&self) {
        self.builder.end();
    }

    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        if !self
            .builder
            .adjusted_current_node_present_but_not_in_html_namespace()
        {
            return false;
        }
        // In html5ever 0.39 this callback is made immediately before the
        // tokenizer tests for "[CDATA[" in a markup declaration. It does not
        // run for declarations inside attributes, comments, or raw HTML text.
        if let Some(chunk) = self.input.peek_front_chunk_mut()
            && let Some(rest) = chunk.strip_prefix(OPEN)
        {
            let section = rest.split_once("]]>").map_or(rest, |(text, _)| text);
            // The tokenizer normalizes CRLF to a single LF. All other bytes
            // retain their lengths, including NUL before tree construction.
            let crlf = section
                .as_bytes()
                .windows(2)
                .filter(|pair| *pair == b"\r\n")
                .count();
            self.bytes_remaining.set(section.len() - crlf);
        }
        true
    }
}

#[derive(Default)]
struct CdataDocument {
    document: Document,
    recording: Cell<bool>,
    spans: RefCell<CdataSpans>,
}

impl CdataDocument {
    fn appended_len(&self, child: &NodeOrText<NodeId>) -> usize {
        match child {
            NodeOrText::AppendText(text) if self.recording.get() => text.len(),
            _ => 0,
        }
    }

    fn record(&self, node: Option<NodeRef<'_>>, size: usize) {
        if let Some(node) = node
            && let Some(len) = node.query(|inner| match &inner.data {
                NodeData::Text { contents } => contents.len(),
                _ => 0,
            })
            && len >= size
        {
            self.spans
                .borrow_mut()
                .entry(node.id)
                .or_default()
                .push(len - size..len);
        }
    }
}

impl TreeSink for CdataDocument {
    type Handle = NodeId;
    type ElemName<'a> = <Document as TreeSink>::ElemName<'a>;
    type Output = (Document, CdataSpans);

    fn finish(self) -> Self::Output {
        (self.document.finish(), self.spans.into_inner())
    }

    fn parse_error(&self, msg: Cow<'static, str>) {
        self.document.parse_error(msg);
    }

    fn get_document(&self) -> NodeId {
        self.document.get_document()
    }

    fn elem_name<'a>(&'a self, node: &'a NodeId) -> Self::ElemName<'a> {
        self.document.elem_name(node)
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> NodeId {
        self.document.create_element(name, attrs, flags)
    }

    fn create_comment(&self, text: StrTendril) -> NodeId {
        self.document.create_comment(text)
    }

    fn create_pi(&self, target: StrTendril, data: StrTendril) -> NodeId {
        self.document.create_pi(target, data)
    }

    fn append(&self, parent: &NodeId, child: NodeOrText<NodeId>) {
        let size = self.appended_len(&child);
        self.document.append(parent, child);
        if size > 0 {
            self.record(self.document.tree.last_child_of(parent), size);
        }
    }

    fn append_before_sibling(&self, sibling: &NodeId, child: NodeOrText<NodeId>) {
        let size = self.appended_len(&child);
        self.document.append_before_sibling(sibling, child);
        if size > 0 {
            self.record(self.document.tree.prev_sibling_of(sibling), size);
        }
    }

    fn append_based_on_parent_node(
        &self,
        element: &NodeId,
        previous: &NodeId,
        child: NodeOrText<NodeId>,
    ) {
        if self.document.tree.parent_of(element).is_some() {
            self.append_before_sibling(element, child);
        } else {
            self.append(previous, child);
        }
    }

    fn append_doctype_to_document(&self, name: StrTendril, public: StrTendril, system: StrTendril) {
        self.document
            .append_doctype_to_document(name, public, system);
    }

    fn get_template_contents(&self, target: &NodeId) -> NodeId {
        self.document.get_template_contents(target)
    }

    fn same_node(&self, left: &NodeId, right: &NodeId) -> bool {
        self.document.same_node(left, right)
    }

    fn set_quirks_mode(&self, mode: QuirksMode) {
        self.document.set_quirks_mode(mode);
    }

    fn add_attrs_if_missing(&self, target: &NodeId, attrs: Vec<Attribute>) {
        self.document.add_attrs_if_missing(target, attrs);
    }

    fn remove_from_parent(&self, target: &NodeId) {
        self.document.remove_from_parent(target);
    }

    fn reparent_children(&self, node: &NodeId, new_parent: &NodeId) {
        self.document.reparent_children(node, new_parent);
    }

    fn is_mathml_annotation_xml_integration_point(&self, node: &NodeId) -> bool {
        self.document
            .is_mathml_annotation_xml_integration_point(node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracking_preserves_html5ever_tree_and_text() {
        for (html, data) in [
            (
                "<svg>before<![CDATA[a<b]]>after<![CDATA[x&y]]><!--note--><text><![CDATA[δ]]></text></svg>",
                "a<bx&yδ",
            ),
            (
                "<svg>before<![CDATA[abc\r\n\0def]]>after</svg>",
                "abc\n\u{fffd}def",
            ),
            (
                "<table><svg><foreignObject><![CDATA[abc\r\n\0def]]>after</foreignObject></svg></table>",
                "abc\ndef",
            ),
            (
                "<svg><title><![CDATA[a<b]]></title></svg><math><mi><![CDATA[x&y]]></mi></math>",
                "a<bx&y",
            ),
            (
                "<div title='<![CDATA[attr]]>'>&lt;![CDATA[escaped]]><!--<![CDATA[comment]]>--><script><![CDATA[literal]]></script></div>",
                "",
            ),
            ("<svg><text><![CDATA[unclosed", "unclosed"),
        ] {
            let (document, spans) = parse(html.to_owned());
            let expected = Document::from(html);
            assert_eq!(document.html(), expected.html(), "input: {html:?}");
            let mut actual = String::new();
            for node in document.root().descendants_it() {
                if let Some(ranges) = spans.get(&node.id) {
                    node.query(|inner| {
                        let NodeData::Text { contents } = &inner.data else {
                            panic!("expected text")
                        };
                        for range in ranges {
                            actual.push_str(&contents[range.clone()]);
                        }
                    });
                }
            }
            assert_eq!(actual, data, "input: {html:?}");
        }
    }
}
