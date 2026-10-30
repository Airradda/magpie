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

use dom_query::{Document, Matcher, NodeId, NodeRef};
use rquickjs::{Array, Ctx, Error, Function, Object, Result, Value, object::Accessor};

#[derive(Clone)]
struct DomNode {
    document: Rc<Document>,
    node_id: NodeId,
}

impl DomNode {
    fn root(html: String) -> Self {
        let document = Rc::new(Document::from(html));
        let node_id = document.root().id;
        Self { document, node_id }
    }

    fn reference(&self) -> NodeRef<'_> {
        NodeRef::new(self.node_id, &self.document.tree)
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
        normalized_text(self.reference().text().as_ref())
    }

    fn data(&self) -> String {
        self.reference().immediate_text().to_string()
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
        Ok(self
            .descendants_including_self()
            .into_iter()
            .filter(|node| node.reference().is_match(&matcher))
            .collect())
    }

    fn attributes(&self) -> Vec<(String, String)> {
        self.reference()
            .attrs()
            .into_iter()
            .map(|attribute| {
                (
                    attribute.name.local.to_string(),
                    attribute.value.to_string(),
                )
            })
            .collect()
    }

    fn get_attribute(&self, key: &str) -> String {
        self.reference()
            .attr(key)
            .map(|value| value.to_string())
            .unwrap_or_default()
    }

    fn with_id(&self, id: &str) -> Option<Self> {
        self.descendants_including_self()
            .into_iter()
            .find(|node| node.get_attribute("id") == id)
    }

    fn with_class(&self, class_name: &str) -> Vec<Self> {
        self.descendants_including_self()
            .into_iter()
            .filter(|node| {
                node.get_attribute("class")
                    .split_ascii_whitespace()
                    .any(|class| class == class_name)
            })
            .collect()
    }

    fn with_tag_name(&self, tag_name: &str) -> Vec<Self> {
        self.descendants_including_self()
            .into_iter()
            .filter(|node| node.node_type().eq_ignore_ascii_case(tag_name))
            .collect()
    }

    fn with_name(&self, name: &str) -> Vec<Self> {
        self.descendants_including_self()
            .into_iter()
            .filter(|node| node.get_attribute("name") == name)
            .collect()
    }
}

fn normalized_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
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
    let tree = Object::new(ctx.clone())?;
    let children = Array::new(ctx.clone())?;
    for (index, child) in node.child_nodes().into_iter().enumerate() {
        children.set(index, node_tree(ctx, child)?)?;
    }
    tree.set("children", children)?;
    tree.set("name", node.node_type())?;
    tree.set("value", node.text())?;
    tree.set("attributes", make_attributes(ctx, &node)?)?;
    Ok(tree)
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
    object.set("innerHTML", node.reference().inner_html().to_string())?;
    object.set("outerHTML", node.reference().html().to_string())?;
    object.set("textContent", node.text())?;
    object.set("tagName", node.tag_name())?;
    object.set("text", node.text())?;
    object.set("data", node.data())?;
    object.set(
        "classList",
        node.get_attribute("class")
            .split_ascii_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    )?;
    object.set("className", node.get_attribute("class"))?;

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
            optional_node_value(&ctx, get_by_id.with_id(&id))
        })?,
    )?;
    let get_by_class = node.clone();
    object.set(
        "getElementsByClassName",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, class_name: String| {
            make_array(&ctx, get_by_class.with_class(&class_name))
        })?,
    )?;
    let get_by_tag = node.clone();
    object.set(
        "getElementsByTagName",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, tag_name: String| {
            make_array(&ctx, get_by_tag.with_tag_name(&tag_name))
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
