# Pagination

Keep named page positions in a component and query Laravel's paginator with the original page URL rather than the update endpoint.

Enable the Oxwire feature for your database driver: `database-sqlite`,
`database-postgres` or `database-mysql`. Add a field named `paginators` of type `Paginators`. In `with`, use
`cx.paginate(&self.paginators, query, per_page).await` for numbered
pages. Use `paginate_named` for a second numbered paginator and
`simple_paginate` or `cursor_paginate` for other paginator types.
Pick a distinct name per paginator on a page. The default numbered
paginator uses `page`.

```blade
{{ books.links('oxwire-pagination::bootstrap') }}
```

Oxwire supplies Tailwind and Bootstrap views. Set
`OxwireConfig::pagination_theme` to `PaginationTheme::Bootstrap` to
change the default Tailwind theme. In the template, pass the selected view
to `links()`. Use `oxwirePaginationView(true)` for simple and cursor
paginators. Pass `page_name` for a named paginator other than the defaults
(`page` for numbered or simple pagination, `cursor` for cursor pagination).

```blade
{{ books.links(oxwirePaginationView()) }}
{{ recent.links(oxwirePaginationView(true), { page_name: 'recent' }) }}
```

Run `oxwire:publish-pagination` from your app console to copy all four
views into `resources/views/vendor/oxwire-pagination/`. The command does
not overwrite files. Laravel checks for an app override before it loads
the bundled view. For an override used by only one component, pass its
view name directly to `links()`. A bare `links()` uses the ordinary
Oxblade paginator view.

Its links call Livewire
pagination actions. You can also use `wire:click="nextPage"`,
`previousPage`, `gotoPage` or `setPage`. Add a paginator name when
the action targets a non-default paginator. Use
`#[oxwire::component(without_url_pagination)]` to keep page changes
out of the URL.

Reset the page when a filter changes. The demo's `#[updated(search)]`
hook calls `self.paginators.reset_page("page")`. Use
`#[updating(paginators.page)]` and `#[updated(paginators.page)]`
to observe browser page changes.

## Cursor URLs shared with PHP

Use stable ordering with a unique tie breaker, such as
`Post::query().order_by(Post::id.desc())`. Both Laravel for Rust and
Eloquent retain a qualified key such as `posts.id` in the cursor if the
query orders by that key. Use the same ordering keys and directions on
both backends. Cursors over common scalar values such as integer IDs and
text are portable. Laravel for Rust can embed Rust-specific type tags for
values such as timestamps, so do not assume every typed cursor is portable.
