# Grayjay DOMParser package

Magpie injects `domParser` into each QuickJS plugin before its script runs. It
parses an HTML string in process and never opens a browser, fetches a URL,
accesses a file, or evaluates markup.

The compatibility target is Grayjay Android revision
[`1c3cb176a6748204da1499d35fbda57032afe742`](https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/app/src/main/java/com/futo/platformplayer/engine/packages/PackageDOMParser.kt).
That host uses jsoup and publishes the package as `domParser`. The pinned
[`source.js`](https://gitlab.futo.org/videostreaming/grayjay/-/blob/1c3cb176a6748204da1499d35fbda57032afe742/app/src/main/assets/scripts/source.js)
and the older [YouTube declaration](https://github.com/futo-org/grayjay-plugin-youtube/blob/c7fff1054fbce40e0bd795b351369127ec2f3e07/plugin.d.ts)
provide the surrounding executable and plugin contract. The YouTube fixture
uses the package declaration rather than treating a browser DOM as available.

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

Selectors search the receiver and its descendants. `querySelector` and
`getElementById` return `null` when there is no match. The plural query methods
return an empty array. Missing attributes are empty strings, matching jsoup's
`Element.attr`. Node handles retain their parsed document, so a node returned
to Rust and called again after another QuickJS entry or garbage collection
keeps working. Each lookup may create a new wrapper object, as the Android host
does, so callers must not use wrapper reference equality as node identity.

`dispose()` exists for package compatibility. It is a no-op because this
implementation owns no V8 proxy or external DOM allocation.

## Deliberate limits

This is not a web browser DOM. It does not support element mutation,
`createElement`, events, styles, layout, script execution, navigation, network
or file loading, `DOMParser` constructors, XML parsing, or browser globals.
Invalid selector diagnostics and edge-case CSS support can differ from jsoup,
and HTML serialization and whitespace normalization can differ at its margins.
The focused fixtures cover real plugin-shaped nested links, entities, malformed
list markup, selector queries, absent results and attributes, traversal, and a
retained node across host calls and garbage collection. They do not establish
full provider or browser compatibility.
