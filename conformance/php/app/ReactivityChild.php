<?php

namespace OxwireOracle;

final class ReactivityChild extends \Livewire\Component
{
    #[\Livewire\Attributes\Reactive]
    public int $number = 0;
    public int $before = 0;
    public int $after = 0;
    public int $own = 0;
    public array $items = [['name' => 'first'], ['name' => 'second']];
    public array $trace = [];

    public function hydrate(): void
    {
        $this->trace = ['hydrate:'.$this->number];
    }

    public function updating(string $path): void
    {
        $this->trace[] = 'updating:'.$path.':'.$this->number.':'.$this->items[0]['name'].':'.$this->items[1]['name'];
    }

    public function updated(string $path): void
    {
        $this->trace[] = 'updated:'.$path.':'.$this->number.':'.$this->items[0]['name'].':'.$this->items[1]['name'];
    }

    public function updatingItems($value, $key): void
    {
        $this->trace[] = 'updating-items:'.$key;
    }

    public function updatingItems0Name($value, $key): void
    {
        $this->trace[] = 'updating-first:'.$key;
    }

    public function updatedItems($value, $key): void
    {
        $this->trace[] = 'updated-items:'.$key;
    }

    public function updatedItems0Name($value, $key): void
    {
        $this->trace[] = 'updated-first:'.$key;
    }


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
