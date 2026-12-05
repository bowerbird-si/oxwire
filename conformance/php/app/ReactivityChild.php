<?php

namespace OxwireOracle;

final class ReactivityChild extends \Livewire\Component
{
    #[\Livewire\Attributes\Reactive]
    public int $number = 0;
    public int $before = 0;
    public int $after = 0;
    public int $own = 0;

    public function updatingNumber(): void
    {
        $this->before = $this->number;
    }

    public function updatedNumber(): void
    {
        $this->after = $this->number;
    }

    public function own_call(): void
    {
        $this->own++;
    }

    public function mutate(): void
    {
        $this->number += 100;
    }

    public function render()
    {
        return view('reactivity-child');
    }
}
