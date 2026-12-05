<?php

namespace OxwireOracle;

use Livewire\Component;
use Livewire\Attributes\Authorize;
use RuntimeException;

trait TracksBoot
{
    public function bootTracksBoot(): void
    {
        $this->mark('feature');
    }

    public function initializeTracksBoot(): void
    {
        $this->mark('initialize');
    }

    public function callTracksBoot($methodName, $params, $returnEarly, $metadata): void
    {
        if ($methodName === 'early_result') {
            $this->mark('intercepted');
            $returnEarly('early');
        }
    }

}

final class Lifecycle extends Component
{
    use TracksBoot;

    public string $trace = '';
    public string $first = 'a';
    public array $form = ['title' => 'b'];

    protected function mark(string $step): void
    {
        $this->trace .= ($this->trace === '' ? '' : '|').$step;
    }

    public function boot(): void { $this->trace = 'boot'; }
    public function mount(): void { $this->mark('mount'); }
    public function booted(): void { $this->mark('booted'); }
    public function hydrate(): void { $this->mark('hydrate'); }
    public function hydrateFirst(): void { $this->mark('hydrate-first'); }
    public function updating(string $path): void { $this->mark('before-'.$path.'-'.$this->first); }
    public function updatingForm(): void { $this->mark('before-form'); }
    public function updatingFormTitle(): void { $this->mark('before-title'); }
    public function updated(string $path): void { $this->mark('after-'.$path.'-'.$this->form['title']); }
    public function updatedForm(): void { $this->mark('after-form'); }
    public function updatedFormTitle(): void { $this->mark('after-title'); }
    public function rendering(): void { $this->mark('rendering'); }
    public function rendered($view, string $html): void
    {
        $this->mark(str_contains($html, 'wire:name="lifecycle"') ? 'rendered' : 'missing-root');
    }
    public function dehydrate(): void { $this->mark('dehydrate'); }
    public function dehydrateFirst(): void { $this->mark('dehydrate-first'); }
    public function exception($e, $stopPropagation): void
    {
        if ($e instanceof RuntimeException && $e->getMessage() === 'handled fixture error') {
            $this->mark('exception');
            $stopPropagation();
        }
    }

    public function save(): void
    {
        $this->mark('save');

        throw new RuntimeException('handled fixture error');
    }

    public function early_result(): string
    {
        $this->mark('executed');

        return 'late';
    }

    public function replace(): void
    {
        $this->enableBackButtonCache();
        $this->skipRender('<article id="replacement">Replaced</article>');
    }

    #[Authorize('fixture-first-policy', 'id')]
    #[Authorize('fixture-second-policy', 'id')]
    public function gated(int $id): void
    {
        $this->mark("gated-$id");
    }

    public function render()
    {
        return view('lifecycle', ['heading' => 'Lifecycle']);
    }
}
