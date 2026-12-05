<?php

namespace OxwireOracle;

final class Nesting extends \Livewire\Component
{
    public int $count = 0;
    public bool $show = true;

    public function increment(): void
    {
        $this->count++;
    }

    public function hide(): void
    {
        $this->show = false;
    }

    public function render()
    {
        return view('nesting');
    }
}
