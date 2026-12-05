<?php

namespace OxwireOracle;

use Livewire\Attributes\Session;
use Livewire\Attributes\Url;
use Livewire\Component;

final class Preferences extends Component
{
    #[Url(as: 'q', history: true, keep: true, except: 'all')]
    public string $filter = 'all';

    #[Url(nullable: true)]
    public ?string $optional = null;

    #[Url(as: 'g')]
    public string $group = 'first';

    #[Session]
    public string $sort = 'name';

    #[Session(key: 'direction.{group}')]
    public string $direction = 'up';

    public function save(): void {}

    public function render()
    {
        return view('preferences');
    }
}
