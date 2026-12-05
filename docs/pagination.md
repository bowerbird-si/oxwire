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

Oxwire supplies Tailwind and Bootstrap views. Its links call Livewire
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

Use `Post::query().order_by("id")` when `id` uniquely orders the
results and the unqualified column is unambiguous. The typed
`Post::id` column encodes `posts.id` in a Laravel for Rust cursor,
while Eloquent encodes `id`. A cursor from one backend only works on
the other when the encoded ordering keys agree.
