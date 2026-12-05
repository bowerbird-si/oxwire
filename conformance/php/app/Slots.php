<?php

namespace OxwireOracle;

final class Slots extends \Livewire\Component
{
    public string $caption = 'Original';

    public function rename(): void
    {
        $this->caption = 'Updated';
    }

    public function render()
    {
        return view('slots');
    }
}
