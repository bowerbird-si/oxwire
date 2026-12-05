<?php

namespace OxwireOracle;

final class PaginationLocal extends \Livewire\Component
{
    use \Livewire\WithPagination, \Livewire\WithoutUrlPagination;

    public function render()
    {
        $rows = ModelRow::query()->orderBy('id')->paginate(1);
        return view('pagination-local', ['label' => $rows->items()[0]->title]);
    }
}
