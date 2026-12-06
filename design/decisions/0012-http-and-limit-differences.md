# 12. HTTP and limit differences

Date: 2026-12-05

## Context

The pinned Livewire 4.4.11 source defines the request and action contracts.
The JavaScript is unchanged. It prompts to reload for 419 and treats other
non-success statuses as request failures. Interceptors can observe exact status
codes, so matching the default dialog alone does not establish parity.

## Decision

| Contract | Livewire 4.4.11 | Oxwire decision |
| --- | --- | --- |
| Raw update body, 1 MiB by default | Reads the body, then throws (500) above the configured limit | **Keep** bounded reads and 413. Reject before buffering beyond the budget or entering the rest of the web middleware group. The route has already matched. **Match** independent null configuration. |
| Batch component count, default 200 | Request-wide, 500 above the limit, nullable | **Match** scope, disabling and status (currently 413). |
| Call count, default 50 | Per component, 500 above the limit, nullable | **Match** per-component counting, disabling and status (currently batch-wide and 413). **Keep** preflight before running any action, so a rejectable batch cannot partially execute. |
| Update path depth, default 10 | Number of dot-separated segments, 500 above the limit, nullable | **Match** scope, disabling and status (currently 413). |
| Decoded value bounds | No corresponding 256 KiB string or 16,384-entry container cap | **Keep** Oxwire's independent decoding budgets, including the JSON parser recursion cap. Raise the string cap to 1 MiB so valid values that fit within the default body limit are not rejected. These caps bound allocations and stack use before MAC verification and typed hydration, including when a Livewire limit is disabled. The associated resource rejection stays 413. |
| Invalid envelope, media type and endpoint | Missing header or non-JSON, missing or empty components and invalid component structure are 404. Laravel recognizes JSON suffix media types. | **Match** 404 and media type recognition. **Match** optional call metadata and the empty PHP array representation of updates. **Keep** rejecting duplicate keys, unsafe decoding, and wrong types rather than performing implicit coercion. |
| Bad call/snapshot shape and typed input | Call/snapshot shape is 404 in production and 500 with debug. Property type errors are 419 in production and surface in debug. | **Match** production/debug distinction for call shape and typed property values. **Keep** untrusted snapshot authentication and framing failures opaque (419) regardless of debug. Oxwire authenticates all snapshots before performing work. |
| Unknown property/invalid path | Missing public root property throws (500). PHP may otherwise interpret keys according to the synthesizer. | **Match** missing public root status. **Keep** strict nested path, index and type checks. Typed Rust state is not open to insertion by a browser path. |
| Locked and reactive writes | Locked rejection is 419. Reactive mutation raises a server exception (500). | **Match**, including protecting locked descendants inside a parent replacement. |
| Checksum failure and throttling | Bad checksum reports 419. No equivalent per-IP failure quota. | **Keep** opaque 419 and the 429 quota. Do not retry on behalf of the client. |
| Snapshot binding, signed origin, original route rematch, bundle identity | No Oxwire session/tenant binding or stricter original-route identity check; Livewire accepts an origin rendered without a route when it still resolves to none | **Keep** 419 for binding/release/identity failure and 404 for changed origin or route. Do not fall through to a weaker policy or run an original handler on replay. |
| CSRF | Laravel web middleware returns 419 on token mismatch | **Match** the expiry behavior and require the web stack even on a custom route. **Keep** Rust's framework-generated error response rather than advertising byte-for-byte Laravel exception pages. |
| Direct lifecycle call or unknown action | Protected lifecycle calls return 500. Unknown methods return a generic 419 in production and 500 in debug. | **Match** the distinction without dispatching either. Never expose a method that was not registered as an action. |
| Action parameter binding | Resolves PHP default arguments, implicit models and container dependencies. Rejects ambiguous mixed argument keys (404, or 500 in debug). | **Match** rejection of mixed keys. **Keep** explicit service injection and typed decoding. Direct `Model<T>` and `Option<Model<T>>` parameters now bind browser keys using the declared `WireModel` loader (GIN-4857). Decode the complete call before loading. A missing row returns 404. Loading does not authorize the current user against the record. |
| Ordinary authorization and explicit HTTP errors | Policy denial rejects the request; explicit HTTP exceptions keep their status | **Match** denial and explicit status (not a success envelope). Preserve custom policy denial statuses when supplied by the application's gate. |
| JSON action errors | Call-indexed status or validation bag on a 200 response; null occupies the result slot | **Match** including non-403 HTTP status (GIN-4849 owns that correction). **Keep** Rust's typed dispatch and pre-dispatch authorization. Do not serialize underlying exceptions into the response. |
| Redirects and flash | Mount redirect is HTTP 302 for a non-Livewire request, update redirects are effects, and non-redirect updates clear new flash | **Match** the observable status/effects and flash behavior. **Keep** typed redirect helpers instead of replacing a shared framework container service per component. |
| History cache | The last mounted or hydrated component can change the request-wide cache flag | **Match** ordinary page/update defaults and per-component enable/disable. **Keep** no-store when any component in a batch needs it, so one component cannot inadvertently cache a sibling's private markup. |
| Resource ceilings on mounts, output, streams and files | No corresponding Oxwire mount count/depth/concurrency, aggregate render byte, stream buffer or inline download ceilings | **Keep** ceilings and early rejection to limit server work. Existing resource errors retain their status. |
| Error bodies | Laravel's negotiated HTML/JSON exception renderer, with expanded debug output | **Keep** the Rust framework's negotiated renderer and generic protocol errors. Do not echo signed state, malformed input, application errors caught by JSON actions or PHP diagnostic details. Match response status and client-visible wire fields independently of the renderer. |

## Consequences

The stock client still sends a single JSON request for an oversized value and
rejects that request. It does not negotiate limits or split that value into
multiple requests. Test that rejection and recovery with a later valid update.
Separate independently configurable Livewire limits from the decoding and
execution bounds that defend the service. Document the latter as Oxwire
differences rather than masking them in the parity matrix.


A streaming update can use the normal HTTP error response until it commits
its first frame. After that frame, an action error or an exceeded frame
budget ends the transport cleanly without a final component envelope.
Returning a body error at that point can discard a frame that has not
flushed yet. It also bypasses the unchanged client's error handler because
the client's stream reader does not catch rejected reads. Clean EOF preserves
the earlier frames and gives the client an empty final payload, which it
already handles as an error. Oxwire does not append an exception page.
