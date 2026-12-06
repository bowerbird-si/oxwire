<?php

namespace OxwireOracle;

final class Modelable extends \Livewire\Component
{
    public array $draft = ['text' => 'start'];

    public function reset_draft(): void
    {
        $this->draft['text'] = 'reset';
    }

    public function render()
    {
        return view('modelable');
    }
}
