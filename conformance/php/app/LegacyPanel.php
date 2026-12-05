<?php

namespace OxwireOracle;

final class LegacyPanel extends \Livewire\Component
{
    public ModelRow $draft;
    protected $rules = ['draft.title' => 'required'];

    public function mount(): void
    {
        $this->draft = ModelRow::findOrFail(1);
    }

    public function save(): void
    {
        $this->validate();
    }

    public function render()
    {
        return view('legacy-panel', ['title' => $this->draft->title]);
    }
}
