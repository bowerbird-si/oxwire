<?php

namespace OxwireOracle;

final class LayoutStack extends \Livewire\Component
{
    public string $label = '';
    public int $count = 0;

    public function mount(string $label): void
    {
        $this->label = $label;
    }

    public function increment(): void
    {
        $this->count++;
    }

    public function render()
    {
        return view('layout-stack');
    }
}
