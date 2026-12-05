<?php

namespace OxwireOracle;

final class Reactivity extends \Livewire\Component
{
    public int $number = 0;

    public function increment(): void
    {
        $this->number++;
    }

    public function render()
    {
        return view('reactivity');
    }
}
