<?php

namespace OxwireOracle;

final class RequestFollowups extends \Livewire\Component
{
    public string $caption = 'None';

    public function select(ModelRow $row): void
    {
        $this->caption = $row->title;
    }

    public function render()
    {
        return view('request-followups');
    }
}
