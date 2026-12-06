# 7. Persistent middleware through route matching

Date: 2026-12-05

## Context

Livewire re-runs the original page route's persistent middleware (authentication, `can`, bindings, and anything
the app adds) on every update. It re-matches the signed method and path against the **current** routes, compares
the URI template and domain, filters the current, ordered middleware stack with its arguments, and resolves the
original route parameters under the current user (`PersistentMiddleware.php:113-242`). Without this, a user who
loses access to a record keeps acting on it through an open page.

A record of which middleware ran at mount can't do the same: it misses a policy added since, a route that now
matches differently, and middleware configuration, and it can't build the route that model binding needs.
Laravel for Rust 0.2 has no public API to match a path to its route and middleware stack
([laravel/rust-framework#860](https://github.com/laravel/rust-framework/issues/860)).

## Decision

- At mount, the signed memo records the route identity (`memo.route`: URI and domain), the page path, method and
  origin.
- On update, before anything is hydrated, Oxwire matches the route again and runs the persistent middleware it
  has against a request rebuilt from the memo. A route that no longer resolves, or a different origin, is a 404,
  as in Livewire. If the context can't be rebuilt, the update fails closed.
- Matching uses the framework's matcher once it offers path matching. Until then, Oxwire's provider builds a
  matcher from the built application's public route listing, kept equal to the framework's routing by tests.
  A second, handler-free router built through the public builder lets the selected policies use native
  model binding and auth responses. The application serves it through `OxwireServiceProvider::router`.
- `persistent_middleware([..])` is Livewire's `addPersistentMiddleware`. The defaults cover session auth,
  email verification and guest redirects. Register typed guards and app policies explicitly. Skip middleware
  that is not on the persistent list.
- Use Laravel's default custom-key scoping unless the provider sets an explicit per-route binding override.
  The public listing does not expose those settings yet ([laravel/rust-framework#911](https://github.com/laravel/rust-framework/issues/911)).
- Component guards stay an optional extra, not a replacement.

## Consequences

- Authorization on updates matches Livewire's.
- Until the framework's matcher exists, Oxwire keeps a second copy of routing semantics; tests keep it honest.
  The same matcher checks update-route overlaps at router preparation, validates the generated URL, and selects
  the stream producer before application globals. Laravel still matches and dispatches the actual handler.
- Model binding is on demand from a replay check. The listing does not expose typed handler arguments.
- Replay takes a fresh trip through the application kernel for its request-local auth state and origin.
  The replay branches at Oxwire's global ingress. Application middleware prepended before that ingress
  also sees the internal request, and the original page handler never runs.
- The tests cover a policy added after mount, a route that rematches differently, a record whose ownership
  changed, middleware that redirects, and a bundled request whose components come from different original
  routes.
