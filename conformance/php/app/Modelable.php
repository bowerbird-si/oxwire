<?php

namespace OxwireOracle;

final class Modelable extends \Livewire\Component
{
    public string $draft = 'start';

    public function reset_draft(): void
    {
        $this->draft = 'reset';
    }

    public function render()
    {
        return view('modelable');
    }
}
