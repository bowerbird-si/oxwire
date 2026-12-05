<?php

namespace OxwireOracle;

use Livewire\Attributes\Layout;
use Livewire\Attributes\Title;
use Livewire\Component;

#[Layout('page-context-layout')]
#[Title('Page context')]
final class PageContext extends Component
{
    public string $message = '';
    public int $count = 0;
    public string $locale = '';

    public function mount(FixtureEntry $entry, int $amount): void
    {
        if ($amount === 0) {
            $this->redirect('/page-context/welcome/4');
        }

        $this->message = $entry->message;
        $this->count = $amount;
        $this->locale = app()->getLocale();
    }

    public function check(): void
    {
        $this->count++;
        $this->message = session()->get('fixture.route-trace', $this->message);
        $this->locale = app()->getLocale();
    }

    public function render()
    {
        return view('page-context');
    }
}
