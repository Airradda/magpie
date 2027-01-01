//! The small, plugin-scoped part of Grayjay's `Utilities` package.
//!
//! The Android host at the pinned Grayjay revision exposes seven methods through
//! the global `utility` object. This module binds those methods to QuickJS and
//! adds the JavaScript-only helpers that the same revision's `source.js`
//! prelude supplies: `URLSearchParams`, `encodePathSegment`, `btoa`, and
//! `atob`. It deliberately provides no filesystem, network, DOM, or browser
//! capabilities.

use std::rc::Rc;

use base64::{Engine as _, engine::general_purpose};
use md5::Md5;
use rquickjs::{Array, Ctx, Error, Function, Object, Result, TypedArray, Value};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

/// Receives plugin log messages after an explicit host opt-in.
///
/// The default runtime sink discards messages. Plugin messages often contain
/// URLs, response fragments, and login state, so a host must choose where and
/// how to redact them before it persists or displays them.
pub trait PluginLogSink {
    /// Receive one message written by `bridge.log` or `console.log`.
    fn log(&self, plugin_id: &str, message: &str);
}

/// A sink used unless the embedding host explicitly opts into plugin logging.
#[derive(Default)]
pub struct DiscardPluginLogSink;

impl PluginLogSink for DiscardPluginLogSink {
    fn log(&self, _: &str, _: &str) {}
}

pub(crate) fn install_host_helpers<'js>(
    ctx: &Ctx<'js>,
    globals: &Object<'js>,
    plugin_id: String,
    log_sink: Rc<dyn PluginLogSink>,
) -> Result<()> {
    let log = Function::new(ctx.clone(), move |message: String| {
        log_sink.log(&plugin_id, &message);
    })?;
    globals.set("__magpiePluginLog", log)?;
    ctx.eval::<(), _>(JAVASCRIPT_HELPERS)?;
    globals.remove("__magpiePluginLog")?;
    Ok(())
}

pub(crate) fn install_utility<'js>(ctx: &Ctx<'js>, globals: &Object<'js>) -> Result<()> {
    let utility = Object::new(ctx.clone())?;

    utility.set("toBase64", Function::new(ctx.clone(), to_base64)?)?;
    utility.set("fromBase64", Function::new(ctx.clone(), from_base64)?)?;
    utility.set("md5", Function::new(ctx.clone(), md5)?)?;
    utility.set("md5String", Function::new(ctx.clone(), md5_string)?)?;
    utility.set("sha256", Function::new(ctx.clone(), sha256)?)?;
    utility.set("sha256String", Function::new(ctx.clone(), sha256_string)?)?;
    utility.set("randomUUID", Function::new(ctx.clone(), random_uuid)?)?;
    globals.set("utility", utility)?;
    Ok(())
}

pub(crate) fn requested_by(config: &serde_json::Value) -> bool {
    ["packages", "packagesOptional"].into_iter().any(|field| {
        config
            .get(field)
            .and_then(serde_json::Value::as_array)
            .is_some_and(|packages| {
                packages
                    .iter()
                    .any(|package| package.as_str() == Some("Utilities"))
            })
    })
}

fn to_base64(value: Value<'_>) -> Result<String> {
    Ok(general_purpose::STANDARD_NO_PAD.encode(bytes_from_js(value)?))
}

fn from_base64<'js>(ctx: Ctx<'js>, value: String) -> Result<TypedArray<'js, u8>> {
    let encoded: Vec<u8> = value
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    let bytes = general_purpose::STANDARD
        .decode(&encoded)
        .or_else(|_| general_purpose::STANDARD_NO_PAD.decode(&encoded))
        .map_err(|_| Error::new_from_js("base64 string", "byte array"))?;
    TypedArray::new(ctx, bytes)
}

fn md5<'js>(ctx: Ctx<'js>, value: Value<'js>) -> Result<TypedArray<'js, u8>> {
    let digest = Md5::digest(bytes_from_js(value)?);
    TypedArray::new(ctx, digest.to_vec())
}

fn digest_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(output, "{byte:02x}").expect("writing to a String cannot fail");
    }
    output
}

fn md5_string(value: String) -> String {
    digest_hex(&Md5::digest(value.as_bytes()))
}

fn sha256<'js>(ctx: Ctx<'js>, value: Value<'js>) -> Result<TypedArray<'js, u8>> {
    let digest = Sha256::digest(bytes_from_js(value)?);
    TypedArray::new(ctx, digest.to_vec())
}

fn sha256_string(value: String) -> String {
    digest_hex(&Sha256::digest(value.as_bytes()))
}

fn random_uuid() -> String {
    Uuid::new_v4().to_string()
}

fn bytes_from_js(value: Value<'_>) -> Result<Vec<u8>> {
    if let Ok(bytes) = TypedArray::<u8>::from_value(value.clone()) {
        // SAFETY: the view stays rooted and we copy immediately without any JS calls.
        return unsafe { bytes.as_bytes() }
            .map(ToOwned::to_owned)
            .ok_or_else(|| Error::new_from_js("Uint8Array", "byte array"));
    }
    let array = Array::from_value(value)
        .map_err(|_| Error::new_from_js("value", "byte array or Uint8Array"))?;
    // Array::iter assumes QuickJS stored the length as an immediate signed integer.
    let length: u32 = array.as_object().get("length")?;
    if length > i32::MAX as u32 {
        return Err(Error::new_from_js_message(
            "Array",
            "bytes",
            "array length is too large",
        ));
    }
    (0..length as usize)
        .map(|index| array.get::<u8>(index))
        .collect()
}

// This is a deliberately narrow adaptation of the URL and base64 helpers in
// Grayjay's pinned app/src/main/assets/scripts/source.js. Defining properties
// rather than lexical globals lets a later full source.js prelude replace them.
const JAVASCRIPT_HELPERS: &str = r#"
    if (typeof globalThis.bridge !== "object" || globalThis.bridge === null) {
        globalThis.bridge = {};
    }
    if (typeof globalThis.bridge.log !== "function") {
        globalThis.bridge.log = globalThis.__magpiePluginLog;
    }
    if (typeof globalThis.console !== "object" || globalThis.console === null) {
        globalThis.console = {};
    }
    if (typeof globalThis.console.log !== "function") {
        globalThis.console.log = function (...values) {
            globalThis.bridge.log(values.map(function (value) {
                return typeof value === "string" ? value : JSON.stringify(value);
            }).join(" "));
        };
    }
    if (typeof globalThis.log !== "function") {
        globalThis.log = function (value) {
            if (value) {
                globalThis.bridge.log(typeof value === "string" ? value : JSON.stringify(value, null, 4));
            }
        };
    }
    if (typeof globalThis.encodePathSegment !== "function") {
        globalThis.encodePathSegment = function (segment) {
            return encodeURIComponent(segment).replace(/[!'()*]/g, function (character) {
                return "%" + character.charCodeAt(0).toString(16);
            });
        };
    }
    if (typeof globalThis.URLSearchParams === "undefined") {
        globalThis.URLSearchParams = class URLSearchParams {
            constructor(init) {
                this._entries = Object.create(null);
                if (typeof init === "string") {
                    if (init !== "") {
                        init = init.replace(/^\?/, "");
                        const attributes = init.split("&");
                        for (let index = 0; index < attributes.length; index += 1) {
                            const attribute = attributes[index];
                            const separator = attribute.indexOf("=");
                            const name = separator < 0 ? attribute : attribute.slice(0, separator);
                            const value = separator < 0 ? "" : attribute.slice(separator + 1);
                            this.append(decodeURIComponent(name), decodeURIComponent(value));
                        }
                    }
                } else if (init instanceof globalThis.URLSearchParams) {
                    init.forEach((value, name) => this.append(name, value));
                }
            }
            append(name, value) {
                value = value.toString();
                if (name in this._entries) this._entries[name].push(value);
                else this._entries[name] = [value];
            }
            delete(name) { delete this._entries[name]; }
            get(name) { return name in this._entries ? this._entries[name][0] : null; }
            getAll(name) { return name in this._entries ? this._entries[name].slice(0) : []; }
            has(name) { return name in this._entries; }
            set(name, value) { this._entries[name] = [value.toString()]; }
            forEach(callback) {
                for (const name in this._entries) {
                    if (Object.prototype.hasOwnProperty.call(this._entries, name)) {
                        for (const value of this._entries[name]) callback.call(this, value, name, this);
                    }
                }
            }
            keys() {
                const keys = [];
                this.forEach((value, name) => keys.push(name));
                return keys[Symbol.iterator]();
            }
            values() {
                const values = [];
                this.forEach(value => values.push(value));
                return values[Symbol.iterator]();
            }
            entries() {
                const entries = [];
                this.forEach((value, name) => entries.push([name, value]));
                return entries[Symbol.iterator]();
            }
            toString() {
                let searchString = "";
                this.forEach((value, name) => {
                    if (searchString.length > 0) searchString += "&";
                    searchString += encodeURIComponent(name) + "=" + encodeURIComponent(value);
                });
                return searchString;
            }
        };
    }
    if (typeof globalThis.btoa !== "function") {
        globalThis.btoa = function (input) {
            input = String(input);
            if (/[^\0-\xFF]/.test(input)) throw new Error("The string to be encoded contains characters outside of the Latin1 range.");
            const table = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let output = "";
            for (let index = 0; index < input.length; index += 3) {
                const left = input.charCodeAt(index);
                const middle = input.charCodeAt(index + 1);
                const right = input.charCodeAt(index + 2);
                output += table[left >> 2];
                output += table[((left & 3) << 4) | (middle >> 4)];
                output += Number.isNaN(middle) ? "=" : table[((middle & 15) << 2) | (right >> 6)];
                output += Number.isNaN(right) ? "=" : table[right & 63];
            }
            return output;
        };
    }
    if (typeof globalThis.atob !== "function") {
        globalThis.atob = function (input) {
            input = String(input).replace(/[\t\n\f\r ]/g, "");
            if (input.length % 4 === 0) input = input.replace(/==?$/, "");
            if (input.length % 4 === 1 || /[^+a-zA-Z0-9/]/.test(input)) {
                throw new Error("Invalid character: the string to be decoded is not correctly encoded.");
            }
            const table = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let output = "";
            let buffer = 0;
            let bits = 0;
            for (const character of input) {
                buffer = (buffer << 6) | table.indexOf(character);
                bits += 6;
                if (bits >= 8) {
                    bits -= 8;
                    output += String.fromCharCode((buffer >> bits) & 255);
                }
            }
            return output;
        };
    }
"#;

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use rquickjs::{Context, Runtime};

    use super::{PluginLogSink, install_host_helpers, install_utility};

    #[derive(Default)]
    struct CapturedLogs(RefCell<Vec<(String, String)>>);

    impl PluginLogSink for CapturedLogs {
        fn log(&self, plugin_id: &str, message: &str) {
            self.0
                .borrow_mut()
                .push((plugin_id.to_owned(), message.to_owned()));
        }
    }

    fn with_utilities<T>(callback: impl FnOnce(rquickjs::Ctx<'_>) -> T) -> T {
        let runtime = Runtime::new().expect("create QuickJS runtime");
        let context = Context::full(&runtime).expect("create QuickJS context");
        context.with(|ctx| {
            let globals = ctx.globals();
            install_host_helpers(
                &ctx,
                &globals,
                "fixture".to_owned(),
                Rc::new(CapturedLogs::default()),
            )
            .expect("install source helpers");
            install_utility(&ctx, &globals).expect("install utility package");
            callback(ctx)
        })
    }

    #[test]
    fn rejects_oversized_sparse_arrays_without_poisoning_the_runtime() {
        with_utilities(|ctx| {
            let caught: bool = ctx
                .eval("try { utility.toBase64(new Array(2 ** 31)); false } catch (e) { true }")
                .unwrap();
            assert!(caught);
            assert_eq!(
                ctx.eval::<String, _>("utility.toBase64([65])").unwrap(),
                "QQ"
            );
        });
    }

    #[test]
    fn matches_the_youtube_plugin_filter_base64_call_with_arrays_and_typed_arrays() {
        with_utilities(|ctx| {
            let actual: String = ctx
                .eval("utility.toBase64([0x0A, 0x02, 0x01, 0x01])")
                .expect("encode YouTube filter bytes");
            assert_eq!(actual, "CgIBAQ");

            let typed_actual: String = ctx
                .eval("utility.toBase64(new Uint8Array([0, 255, 128, 1]))")
                .expect("encode typed bytes");
            assert_eq!(typed_actual, "AP+AAQ");
        });
    }

    #[test]
    fn round_trips_unicode_bytes_and_hashes_known_utf8_vectors() {
        with_utilities(|ctx| {
            let actual: String = ctx
                .eval(
                    r#"
                    const text = "snowman ☃";
                    const input = new Uint8Array([115, 110, 111, 119, 109, 97, 110, 32, 226, 152, 131]);
                    const decoded = utility.fromBase64(utility.toBase64(input));
                    JSON.stringify({
                        bytes: Array.from(decoded),
                        md5: Array.from(utility.md5(input)),
                        sha: Array.from(utility.sha256(input)),
                        md5String: utility.md5String(text),
                        shaString: utility.sha256String(text),
                    });
                    "#,
                )
                .expect("exercise binary and hash helpers");
            assert_eq!(
                actual,
                r#"{"bytes":[115,110,111,119,109,97,110,32,226,152,131],"md5":[191,20,8,157,82,221,23,229,21,216,248,230,245,87,155,172],"sha":[6,171,42,140,96,173,253,239,194,14,159,38,172,88,169,21,30,183,22,200,195,211,75,140,240,52,174,26,0,176,162,10],"md5String":"bf14089d52dd17e515d8f8e6f5579bac","shaString":"06ab2a8c60adfdefc20e9f26ac58a9151eb716c8c3d34b8cf034ae1a00b0a20a"}"#
            );
        });
    }

    #[test]
    fn rejects_invalid_base64_and_creates_distinct_rfc4122_v4_ids() {
        with_utilities(|ctx| {
            let result: String = ctx
                .eval(
                    r#"
                    let rejected = false;
                    try { utility.fromBase64("not valid!"); } catch (_) { rejected = true; }
                    const first = utility.randomUUID();
                    const second = utility.randomUUID();
                    JSON.stringify({ rejected, first, second });
                    "#,
                )
                .expect("exercise utility failures and UUIDs");
            let value: serde_json::Value =
                serde_json::from_str(&result).expect("decode fixture result");
            assert_eq!(value["rejected"], true);
            let first = value["first"].as_str().expect("first UUID string");
            let second = value["second"].as_str().expect("second UUID string");
            let first = uuid::Uuid::parse_str(first).expect("first UUID shape");
            let second = uuid::Uuid::parse_str(second).expect("second UUID shape");
            assert_eq!(first.get_version_num(), 4);
            assert_eq!(second.get_version_num(), 4);
            assert_eq!(first.get_variant(), uuid::Variant::RFC4122);
            assert_eq!(second.get_variant(), uuid::Variant::RFC4122);
            assert_ne!(first, second);
        });
    }

    #[test]
    fn preserves_pinned_source_url_and_latin1_helper_behavior() {
        with_utilities(|ctx| {
            let actual: String = ctx
                .eval(
                    r#"
                    const params = new URLSearchParams("tag=one&tag=two&space=a%20b");
                    params.append("encoded", "a/b?");
                    let rejectsUnicode = false;
                    try { btoa("☃"); } catch (_) { rejectsUnicode = true; }
                    JSON.stringify({
                        tags: params.getAll("tag"),
                        value: params.toString(),
                        path: encodePathSegment("a/b!"),
                        latin1: atob(btoa("\x00\xff")),
                        rejectsUnicode,
                    });
                    "#,
                )
                .expect("exercise source.js helpers");
            assert_eq!(
                actual,
                r#"{"tags":["one","two"],"value":"tag=one&tag=two&space=a%20b&encoded=a%2Fb%3F","path":"a%2Fb%21","latin1":"\u0000ÿ","rejectsUnicode":true}"#
            );
        });
    }

    #[test]
    fn decodes_unpadded_latin1_and_rejects_misplaced_padding() {
        with_utilities(|ctx| {
            let actual: String = ctx
                .eval(
                    r#"
                JSON.stringify({
                    one: atob("YQ"), two: atob("YWI"), padded: atob("YQ=="),
                    spaces: atob(" Y W I=\n"),
                    empty: atob(""), nativeSpaces: Array.from(utility.fromBase64(" YWI= ")),
                    rejected: ["Y", "YQ=", "YQ===", "Y=Q="].every(value => {
                        try { atob(value); return false; } catch (_) { return true; }
                    })
                });
            "#,
                )
                .unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&actual).unwrap(),
                serde_json::json!({"one":"a","two":"ab","padded":"a","spaces":"ab","empty":"","nativeSpaces":[97,98],"rejected":true})
            );
        });
    }

    #[test]
    fn query_helpers_preserve_duplicate_keys_and_handle_object_property_names() {
        with_utilities(|ctx| {
            let actual: String = ctx
                .eval(
                    r#"
                const params = new URLSearchParams("k=a&k=b&constructor=value&__proto__=safe");
                const tokens = new URLSearchParams("token=YWJjZA==&expr=a=b=c&encoded=a%3Db&empty=&bare");
                if (tokens.get("token") !== "YWJjZA==" || tokens.get("expr") !== "a=b=c" || tokens.get("encoded") !== "a=b" || tokens.get("empty") !== "" || tokens.get("bare") !== "") throw new Error("query value truncated");
                const copied = new URLSearchParams(params);
                params.delete("constructor");
                JSON.stringify({
                    keys: Array.from(copied.keys()),
                    values: copied.getAll("k"),
                    constructor: copied.get("constructor"),
                    proto: copied.get("__proto__"),
                    independent: params.has("constructor") === false && copied.has("constructor"),
                    copiedQuery: copied.toString()
                });
            "#,
                )
                .unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&actual).unwrap(),
                serde_json::json!({"keys":["k","k","constructor","__proto__"],"values":["a","b"],
                    "constructor":"value","proto":"safe","independent":true,
                    "copiedQuery":"k=a&k=b&constructor=value&__proto__=safe"})
            );
        });
    }

    #[test]
    fn forwards_explicit_logs_to_the_plugin_scoped_sink_without_printing_them() {
        let runtime = Runtime::new().expect("create QuickJS runtime");
        let context = Context::full(&runtime).expect("create QuickJS context");
        let logs = Rc::new(CapturedLogs::default());
        context.with(|ctx| {
            let globals = ctx.globals();
            install_host_helpers(&ctx, &globals, "private-plugin".to_owned(), logs.clone())
                .expect("install source helpers");
            ctx.eval::<(), _>(r#"bridge.log("token value is held by the host sink"); log("once"); console.log("console", 2);"#)
                .expect("log message");
        });
        assert_eq!(
            logs.0.borrow().as_slice(),
            [
                (
                    "private-plugin".to_owned(),
                    "token value is held by the host sink".to_owned()
                ),
                ("private-plugin".to_owned(), "once".to_owned()),
                ("private-plugin".to_owned(), "console 2".to_owned())
            ]
        );
    }
}
