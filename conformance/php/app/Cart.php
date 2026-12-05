<?php

namespace OxwireOracle;

use Livewire\Attributes\Computed;
use Livewire\Component;

final class Cart extends Component
{
    public int $quantity = 2;

    protected int $reads = 0;

    #[Computed]
    public function total(): int
    {
        return $this->quantity * 10 + $this->reads++;
    }

    #[Computed(persist: true)]
    public function pinned(): int
    {
        return $this->quantity * 2;
    }

    #[Computed(cache: true, key: 'cart-shared')]
    public function shared(): int
    {
        return $this->quantity * 3;
    }

    public function add(): int
    {
        $total = $this->total;
        $this->quantity++;

        return $total;
    }

    public function renew(): void
    {
        $this->quantity++;
        unset($this->pinned, $this->shared);
    }

    public function clear(): void
    {
        $this->reset('quantity');
    }

    public function render()
    {
        return view('cart');
    }
}
