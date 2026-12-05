<?php

namespace OxwireOracle;

final class ModelableInput extends \Livewire\Component
{
    #[\Livewire\Attributes\Modelable]
    public string $value = '';

    public function render()
    {
        return view('modelable-input');
    }
}
