<?php

namespace OxwireOracle;

use Illuminate\View\View;
use Livewire\Attributes\Locked;
use Livewire\Component;

/** Exercise live property input and a server action on consecutive updates. */
final class Counter extends Component
{
    public int $count = 0;

    #[Locked]
    public string $label = 'Counter';

    public function mount(): void
    {
        // Used to check lifecycle dispatch rules without side effects.
    }

    public function take_large(string $data): int
    {
        return strlen($data);
    }

    public function increment(): void
    {
        $this->count++;
    }

    public function render(): View
    {
        return view('counter');
    }
}
