<?php

namespace OxwireOracle;

final class PaginationPanel extends \Livewire\Component
{
    use \Livewire\WithPagination;

    public bool $show = false;
    public int $before = 0;
    public int $after = 0;

    public function reveal(): void
    {
        $this->show = true;
    }

    public function updatingPage(): void
    {
        $this->before = $this->getPage();
    }

    public function updatedPage(): void
    {
        $this->after = $this->getPage();
    }

    public function paginationSimpleView(): string
    {
        return 'livewire::simple-bootstrap';
    }

    public function render()
    {
        if (!$this->show) {
            return view('pagination-panel');
        }

        $rows = ModelRow::query()->orderBy('id')->paginate(1);
        $simple = ModelRow::query()->orderBy('id')->simplePaginate(1, ['*'], 'other');
        $cursor = ModelRow::query()->orderByDesc('fixture_rows.id')->orderBy('fixture_rows.title')->cursorPaginate(1);
        return view('pagination-panel', [
            'row' => $rows->items()[0]->title,
            'rows' => $rows,
            'simple' => $simple,
            'simple_row' => $simple->items()[0]->title,
            'cursor_row' => $cursor->items()[0]->title,
            'previous_cursor' => $cursor->previousCursor()?->encode(),
            'next_cursor' => $cursor->nextCursor()?->encode(),
            'pagination_path' => parse_url($rows->url(1), PHP_URL_PATH),
        ]);
    }
}
