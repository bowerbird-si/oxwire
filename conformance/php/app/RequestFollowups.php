<?php

namespace OxwireOracle;

final class RequestFollowups extends \Livewire\Component
{
    public string $caption = 'None';

    #[\Livewire\Attributes\Renderless]
    public function emit_frame(): void
    {
        $this->stream(content: 'kept', name: 'answer');
    }

    public function select(ModelRow $row): void
    {
        $this->caption = $row->title;
    }

    public function render()
    {
        return view('request-followups');
    }
}
