<?php

namespace OxwireOracle;

final class SlotPanel extends \Livewire\Component
{
    public int $own = 0;

    public function add_one(): void
    {
        $this->own++;
    }

    public function render()
    {
        return view('slot-panel');
    }
}
