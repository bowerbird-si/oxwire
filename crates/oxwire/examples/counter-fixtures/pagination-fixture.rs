use laravel::model::model;
use oxwire::{Paginators, prelude::*};

#[model(table = "fixture_rows")]
struct PaginationRow {
    id: i64,
    title: String,
}

#[oxwire::component(view = "counter-fixture::pagination-panel")]
#[derive(Serialize, Deserialize, Default)]
pub struct PaginationPanel {
    paginators: Paginators,
    show: bool,
    before: u64,
    after: u64,
}

#[oxwire::actions]
impl PaginationPanel {
    pub fn reveal(&mut self) {
        self.show = true;
    }

    #[updating(paginators.page)]
    fn old_page(&mut self) {
        self.before = self.paginators.page("page");
    }

    #[updated(paginators.page)]
    fn new_page(&mut self) {
        self.after = self.paginators.page("page");
    }

    async fn with(&self, #[cx] cx: &mut Cx) -> Result<Value> {
        if !self.show {
            return Ok(Value::Null);
        }
        let query = || PaginationRow::query().order_by("id");
        let rows = cx.paginate(&self.paginators, query(), 1).await?;
        let simple = cx.simple_paginate(&self.paginators, query(), 1, "other").await?;
        let cursor = cx
            .cursor_paginate(
                &self.paginators,
                PaginationRow::query()
                    .order_by(PaginationRow::id.desc())
                    .order_by(PaginationRow::title),
                1,
                "cursor",
            )
            .await?;
        let path = rows
            .url(1)
            .parse::<axum::http::Uri>()
            .ok()
            .map(|uri| uri.path().trim_start_matches('/').to_owned());
        Ok(json!({
            "row": rows.items().first().map(|row| &row.title),
            "rows": rows,
            "simple": simple,
            "simple_row": simple.items().first().map(|row| &row.title),
            "cursor_row": cursor.items().first().map(|row| &row.title),
            "next_cursor": cursor.next_cursor(),
            "previous_cursor": cursor.previous_cursor(),
            "pagination_path": path,
        }))
    }
}

#[oxwire::component(without_url_pagination, view = "counter-fixture::pagination-local")]
#[derive(Serialize, Deserialize, Default)]
pub struct PaginationLocal {
    paginators: Paginators,
}

#[oxwire::actions]
impl PaginationLocal {
    async fn with(&self, #[cx] cx: &mut Cx) -> Result<Value> {
        let rows = cx
            .paginate(&self.paginators, PaginationRow::query().order_by("id"), 1)
            .await?;
        Ok(json!({"label": rows.items().first().map(|row| &row.title)}))
    }
}
