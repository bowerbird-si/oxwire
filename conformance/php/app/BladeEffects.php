<?php

namespace OxwireOracle;

final class BladeEffects extends \Livewire\Component
{
    public int $count = 0;

    public function advance(): void
    {
        $this->count++;
    }

    public function render()
    {
        return view('blade-effects');
    }
}
