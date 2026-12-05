<?php

namespace OxwireOracle;

final class NestingChild extends \Livewire\Component
{
    public int $count = 0;

    public function mount(int $seed): void
    {
        $this->count = $seed;
    }

    public function increment(): void
    {
        $this->count++;
    }

    public function render()
    {
        return view('nesting-child');
    }
}
