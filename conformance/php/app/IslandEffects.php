<?php

namespace OxwireOracle;

final class IslandEffects extends \Livewire\Component
{
    public int $count = 0;

    public function advance(): void
    {
        $this->count++;
        $this->skipRender();
        $this->renderIsland('left');
        $this->renderIsland('right');
    }

    public function render()
    {
        return view('island-effects');
    }
}
