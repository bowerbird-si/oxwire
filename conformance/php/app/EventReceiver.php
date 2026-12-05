<?php

namespace OxwireOracle;

use Livewire\Attributes\On;
use Livewire\Component;

final class EventReceiver extends Component
{
    public int $received = 0;

    #[On('delivery')]
    public function receive(int $amount): void
    {
        $this->received += $amount;
    }

    public function save(): void
    {
        $this->dispatch('saved');
    }

    public function render()
    {
        return view('event-receiver');
    }
}
