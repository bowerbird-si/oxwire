<?php

namespace OxwireOracle;

final class ModelPanel extends \Livewire\Component
{
    public ?ModelRow $primary = null;
    public \Illuminate\Database\Eloquent\Collection $rows;

    public function mount(): void
    {
        $this->primary = ModelRow::findOrFail(1);
        $this->rows = ModelRow::query()->orderByDesc('id')->get();
    }

    public function swap(): void
    {
        $this->primary = $this->rows->first();
    }

    public function render()
    {
        return view('model-panel', [
            'title' => $this->primary->title,
            'collection' => $this->rows->pluck('title')->implode(', '),
        ]);
    }
}
