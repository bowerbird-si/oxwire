<?php

namespace OxwireOracle;

use Livewire\Component;
use Livewire\WithFileUploads;

final class Uploads extends Component
{
    use WithFileUploads;

    public $photo = null;
    public array $photos = [];
    public string $uploaded = '';

    public function updatedPhoto()
    {
        $this->uploaded = $this->photo?->getClientOriginalName() ?? '';
    }

    public function preview()
    {
        return $this->photo?->temporaryUrl() ?? '';
    }

    public function render()
    {
        return view('uploads');
    }
}
