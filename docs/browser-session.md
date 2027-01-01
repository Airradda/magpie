# Browser session

`magpie::browser` is the app-facing browser contract. It contains no GPUI CE,
Wry, GTK, WebKitGTK, WebView2, or WKWebView types. A native adapter will later
implement `BrowserSessionFactory` and `BrowserSession` on its UI thread.

## Capabilities and opening

Ask `BrowserSessionFactory::capabilities` before opening a session. The factory
reports options it can honor at construction time, then `open` either honors
every requested option or returns `BrowserError::Unsupported`. It never drops
an option silently.

`user_agent` is an open-time option. A Wry adapter can configure it on the
builder, but Wry 0.57 has no post-open WebView setter. There is therefore no
dynamic `set_user_agent` command. A backend without construction-time
user-agent support rejects an open request with
`Unsupported(UserAgentConfiguration)`.

The synchronous cookie methods are only available when a backend can satisfy
them without blocking or pumping a nested UI loop. In particular, a later Wry
adapter must advertise `CookieAccess` only after it has a real safe path for
the pinned backend. The contract does not turn an asynchronous native callback
into a blocking cookie call.

`CookieAccess` covers basic jar operations and `CookieQuery` requests without
a URL. When `CookieQuery::name` is present, every implementation must return
only cookies with that exact name. URL-scoped queries are separate:
`CookieQuery::url` requires `CookieUrlFiltering`, which promises that the
backend applies its native cookie applicability rules for that URL. A backend
without that capability returns `Unsupported(CookieUrlFiltering)`; it must
never silently substitute an unfiltered whole-jar result. This keeps basic jar
access usable on backends whose pinned native API cannot answer origin queries
honestly, without adding a partial RFC cookie engine to this interface.

## JavaScript completion

`evaluate_javascript` starts an evaluation and returns a
`JavaScriptEvaluationId`. It does not wait for a JavaScript value. The adapter
emits `JavaScriptFinished` or `JavaScriptFailed` through `next_event` once its
backend callback runs. Evaluation IDs are never reused during a session.

This matches Wry 0.57's callback-based script evaluation and avoids blocking
the UI thread or entering a nested event loop. Closing a session drops pending
evaluation completions.

## Profiles and persistent storage

Each session has one `BrowserProfile`. Plugin identifiers must be non-empty,
lowercase ASCII file-name components using `a-z`, `0-9`, `.`, `_`, and `-`.
They may not end in dots and may not use the Windows device basenames `con`,
`prn`, `aux`, `nul`, `com1` through `com9`, or `lpt1` through `lpt9`, including
extensions. This rejects path separators, traversal names, and platform path
aliases before deriving a persistent child directory.

`ProfileStorage::Persistent { root_dir }` is a root, not a final browser data
directory. `BrowserProfile::persistent_data_dir` derives the final path as
`root_dir / plugin_id`; the root must be absolute. Before opening a native
profile, an adapter must canonicalize the usable root, derive this child path,
and claim that canonical location and its native WebView context exclusively.
It rejects an already-bound location with `PersistentProfileInUse`. A second
open for the same plugin therefore fails until the first session closes. Two
valid plugin IDs map to different child paths.

On Linux, `ProfileLease::acquire` creates private directories beneath a
host-controlled root. The root and plugin directory must belong to the
effective user and allow no group or other access. Protect the root and
its ancestors from replacement. Plugin directory symlinks and non-UTF-8
paths are rejected. Root aliases resolve to the same advisory lock.

Every cooperating process must acquire this lock before using WebKit
storage. Keep the lease until the WebView and its dedicated WebContext
are released. The probe uses a temporary root. Restoring cookies and
local storage across native sessions still requires validation.

## Request observation and lifecycle

Observer IDs are monotonically assigned and never reused in a session.
Stopping an observer discards events already queued for that ID and drops any
later native callbacks for it. `HeaderCapture::Named` compares HTTP field names
with ASCII case-insensitive matching. An adapter must reject observation when
it cannot provide the requested request or response header scope.

`next_event` is non-blocking. `close` is idempotent, drops all pending native
callbacks and queued events, then emits one `Closed` event. All later commands
return `BrowserError::Closed`, except `close` and `next_event`. Repeated `close`
calls return `Ok(())` and leave the event queue unchanged. `next_event` remains
available to drain that one `Closed` event and then returns `Ok(None)`.

The interface puts no `Send` or `Sync` bound on factories, sessions,
callbacks, or futures. It leaves GTK/GLib and native WebViews on their required
UI thread.

## Current status

The repository implements the contract helpers and a deferred-completion mock.
The standalone Wayland probe verifies URL-filtered cookies and cross-process
profile isolation for cookies and localStorage. See the [probe instructions](../probes/linux-webview/README.md).
A production native BrowserSession adapter, login flow and request-header
capture still need implementation and adapter-level tests.

The shape covers Grayjay's public desktop browser needs, including URL-scoped
state, navigator/user-agent behavior, and JavaScript-driven browser simulation.
It does not copy that simulator or claim that a real WebView provides its
fingerprinting behavior. See the [upstream browser
builder](https://github.com/futo-org/Grayjay.Desktop/blob/master/Grayjay.ClientServer/Browser/BrowserSimulatorBuilder.cs).

## Request header scope

The host creates a `RequestHeaderScope` for each approved plugin and origin.
It combines the global names from `headersToFind` with names from exact,
case-insensitive host matches in `domainHeadersToFind`. Use canonical URL
host names, without ports or wildcards. Global names still require the same
plugin, scheme, host and effective port. The scope accepts HTTPS and numeric
loopback HTTP for local fixtures.

An adapter must use the session owner and actual request URL on every hop
before copying values. The scope stores names only. It neither grants origin
approval nor forwards values to plugins. The Linux example exercises this
filter with synthetic data. Provider configuration loading, redirects and
production authentication remain outside the probe.

Pass the selected Grayjay authentication object to
`RequestHeaderScope::from_authentication`. The caller supplies the approved
origin separately. Neither a login URL nor a domain key grants permission to
observe an origin. Missing or null lists contribute no names. Malformed field
shapes reject the scope. The Wayland header probe uses this same entry point
with synthetic configuration. The host still needs to select the appropriate
authentication object for a real provider.

On Linux, hold a `browser::linux::RequestHeaderObserver` for the intended
observation lifetime. It uses a weak WebView reference and disconnects on
drop. Each initial resource request is checked against the session owner and
actual URL before matching fields reach a host callback. The callback receives
borrowed names and values. Keep them out of logs and plugin JavaScript.

This hook does not implement the full BrowserSession request event stream.
It provides no guarantee for redirect hops or fields added later by WebKit.
Other platforms have no equivalent hook in Magpie yet.

## Login requirement tracking

Create a fresh `LoginRequirements` for each attempt and discard it on
cancellation or close. Feed only successful top-level navigations, applicable
cookie names and accepted header names from host-approved requests. The
tracker checks the profile ID. It relies on the caller to enforce origin
approval and isolate attempts within the same profile.

All configured conditions must be met. Cookie names are case-sensitive.
Header names and exact domain keys are ASCII case-insensitive. Completion
URLs require HTTPS and match parsed URLs including queries unless the
configured suffix is `?*`, which ignores the query only. No configured
conditions means no automatic completion. A satisfied tracker alone cannot
authorize a session. The caller still validates the collected state and
handles user cancellation. The production login window is not wired yet.

## Preparing a login

`LoginPlan::prepare` combines the host-selected profile, optional user-agent
override, initial HTTPS navigation and completion requirements for one attempt.
The host must approve the parsed login URL independently. Invalid inputs and
denied URLs return no plan. Empty user-agent overrides use the browser default.
Pass the options to the factory before navigating. This helper performs no
navigation and grants no redirect or request-observation permissions.

Use `LoginPlan::open` to check both the factory and the opened session against
the plan. Cookie requirements need native URL filtering and cookie access.
Header requirements need request observation. The returned session has not
navigated yet. Install scoped observers before submitting the returned request
and close the session if setup fails. The Linux initial-request hook alone
does not establish full request observation support.

Use `LoginPlan::start` for managed navigation. Its setup callback installs
the host's scoped observers and returns a guard held for the attempt.
The caller must supply the correct observation policy. Setup and navigation
errors close the session. Explicit cancellation reports close errors, while
dropping the attempt performs best-effort cleanup. The plan fields are private
so the approved URL cannot be replaced before managed navigation.

Drain login events through `LoginAttempt::next_event` so only the current
top-level navigation can supply completion evidence. The host must approve
the final URL separately from the initial URL. Failed, superseded and duplicate
finishes do not count. Events are still returned to the caller. Approval here
controls evidence only and does not prevent the browser from following a
redirect. Cookie and header requirements remain separate.

Call `LoginAttempt::check_cookies` with a separately approved HTTPS URL
when cookie evidence is needed. It uses the session's URL-filtered query,
propagates backend failures and records only matching names. A successful
query can still leave requirements outstanding. Name coverage does not
establish that a provider accepts a session.

After installing a scoped observer during setup, call
`LoginAttempt::set_header_source` with its ID and host-approved scope before
draining events. Only matching request starts contribute header names. Empty
fields and the Grayjay Authorization placeholder `undefined` are ignored.
The tracker stores no values. The original events still contain sensitive
fields and must stay host-side. Clear the source when stopping observation.

For providers requiring several origins, use `set_header_sources` to replace
the full set of approved observer and scope pairs. The observer ID and
request origin must match the same entry. The single-source setter still
replaces all entries, and passing `None` clears them all. Replacing sources
does not discard requirements already met during the same login attempt.

## Provider warning before login

A nonblank string in the selected authentication object's `loginWarning`
blocks both `open` and `start`. Read `pending_warning` before consuming the
plan. Display the provider text literally alongside the separately returned
destination origin. On explicit acceptance call `acknowledge_warning` on
that plan only. On cancellation drop the plan. This contract is covered by
synthetic fixtures. Real provider field compatibility remains unverified.

On Linux, pass the plan to `browser::linux::show_login_warning` on the GTK
thread. Cancel is the default. Only Continue delivers an acknowledged plan
to the callback. The `linux_login_warning` example exercises synthetic GTK
responses and literal text rendering without opening a provider.

For an optional Grayjay `loginButton`, the host can call
`LoginAttempt::activate_login_button` once after the login page is ready.
Approve the selector and URL together. Declining consumes the action.
The script checks the exact initial URL again and passes the selector as
a JSON string to querySelector. A redirect or absent button returns false.
A dispatched click is not evidence of login. Keep script contents private
because the initial URL can contain query parameters.
