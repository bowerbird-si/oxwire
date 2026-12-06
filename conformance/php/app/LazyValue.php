<?php

namespace OxwireOracle;

#[\Livewire\Attributes\Lazy]
final class LazyValue extends \Livewire\Component
{
    public string $value = '';

    public function placeholder(): string
    {
        return '<section>Loading</section>';
    }

    public function mount(string $seed): void
    {
        $this->value = $seed;
    }

    protected function getListeners(): array
    {
        return ["loaded.{$this->value}" => 'change'];
    }

    public function change(string $text): void
    {
        $this->value = $text;
    }

    public function render()
    {
        return view('lazy-value');
    }
}
