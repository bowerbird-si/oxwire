<?php

namespace OxwireOracle;

final class IslandsInline extends \Livewire\Component
{
    public int $count = 0;
    public bool $polling = false;

    public function increment(): void
    {
        $this->count++;
    }

    public function explicit(): void
    {
        $this->renderIsland('eager', with: ['label' => 'Runtime']);
    }

    public function stream_items(): void
    {
        $this->skipRender();
        $this->streamIsland('items', mode: 'append');
        $this->streamIsland('items', '<li>Stream</li>', mode: 'prepend');
    }

    public function start_poll(): void
    {
        $this->polling = true;
    }

    public function tick(): void
    {
        $this->polling = false;
        $this->count++;
    }

    public function with(): array
    {
        return ['pollDisplay' => $this->polling ? 'block' : 'none'];
    }

    public function render()
    {
        return view('islands-inline');
    }
}
