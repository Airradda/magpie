# Grayjay DOMParser package

Magpie injects `domParser` into each QuickJS plugin before its script runs. It
parses an HTML string in process and never opens a browser, fetches a URL,
accesses a file, or evaluates markup.

The compatibility target is Grayjay Android revision
[`1c3cb176a6748204da1499d35fbda57032afe742`](https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/app/src/main/java/com/futo/platformplayer/engine/packages/PackageDOMParser.kt).
That host pins jsoup 1.21.2 in its [Android build](https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/app/build.gradle#L199) and publishes the package as `domParser`. The pinned
[`source.js`](https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/app/src/main/assets/scripts/source.js)
and the older [YouTube declaration](https://github.com/futo-org/grayjay-plugin-youtube/blob/c7fff1054fbce40e0bd795b351369127ec2f3e07/plugin.d.ts)
provide the surrounding executable and plugin contract. The YouTube fixture
uses the package declaration rather than treating a browser DOM as available.

HTML template contents participate in the element tree. Selectors, parent
and child traversal, HTML serialization and `toNodeTree()` see the same
children, including nested templates.

## Supported package API

`domParser.parseFromString(html)` returns a `DOMNode`. Parsing follows HTML5
error recovery through `dom_query` 0.28.0. The returned node supports the
Grayjay Android names below.

- Properties: `nodeType`, `childNodes`, `firstChild`, `lastChild`,
  `parentNode`, `parentElement`, `attributes`, `innerHTML`, `outerHTML`,
  `textContent`, `tagName`, `text`, `data`, `classList`, and `className`.
- Methods: `getAttribute`, `getElementById`, `getElementsByClassName`,
  `getElementsByTagName`, `getElementsByName`, `querySelector`,
  `querySelectorAll`, `toNodeTree`, `toNodeTreeJson`, and `dispose`.

Selectors search the receiver and its descendants. Selector relationships stop
at the receiver boundary, including ancestor and sibling combinators. `:root`
matches the receiver element or the first element child of a document. Class
selectors and `getElementsByClassName` use Java-style Unicode case comparison
and character whitespace rules. `classList` uses Java regex whitespace and
preserves the first occurrence of each token. Attribute equality, prefix,
suffix and substring selectors compare values case-insensitively. The selector
engine uses CSS token matching for `~=`, which jsoup treats as a regex.
`:contains("text")` searches normalized visible text case-insensitively.
`getElementsByName` trims names and uses Java-style Unicode case comparison.
Positional pseudo-classes on the receiver can differ from jsoup because the
matcher does not see the receiver's siblings.

`querySelector` and `getElementById` return `null` when there is no match. The plural query methods
return an empty array. Missing attributes are empty strings, matching jsoup's
`Element.attr`. Node handles retain their parsed document, so a node returned
to Rust and called again after another QuickJS entry or garbage collection
keeps working. Each lookup may create a new wrapper object, as the Android host
does, so callers must not use wrapper reference equality as node identity.

`textContent` extracts visible text with block separators and preserves preformatted whitespace. Script/style contents, comments, and foreign-content CDATA are available through `data`. As in the Android host, `text` falls back to data when visible text is empty. Class lists remove duplicates, named lookups require the attribute to exist, and empty ID/class queries throw. These behaviors follow [jsoup 1.21.2](https://github.com/jhy/jsoup/blob/jsoup-1.21.2/src/main/java/org/jsoup/nodes/Element.java). Text traversal and node-tree conversion use iterative host traversal.

`dispose()` exists for package compatibility and is a no-op. There is no V8 proxy to release. Parsed documents are released when their last native wrapper is collected; disposal does not immediately invalidate a referenced wrapper.

## Deliberate limits

This is not a web browser DOM. It does not support element mutation,
`createElement`, events, styles, layout, script execution, navigation, network
or file loading, `DOMParser` constructors, XML parsing, or browser globals.
Invalid selector diagnostics and edge-case CSS support can differ from jsoup,
and HTML serialization and whitespace normalization can differ at its margins.
The parser records foreign-content CDATA separately from neighboring text for
`data`. Visible text and HTML serialization still treat CDATA as parsed text,
so they can differ from jsoup for CDATA whitespace and delimiters.

The direct `dom_query` dependency remains pinned to 0.28.0. Version 0.30.0
uses newer html5ever and selector versions and still merges adjacent text nodes;
the CDATA adapter depends on the pinned tokenizer callback and input buffering.
A parser upgrade needs a selector and CDATA compatibility check.
The focused fixtures cover real plugin-shaped nested links, entities, malformed
list markup, selector queries, absent results and attributes, traversal, and a
retained node across host calls and garbage collection, script data, preformatted/block text, empty/case-sensitive lookup inputs, and a 1500-level node-tree conversion. They do not establish
full provider or browser compatibility.
