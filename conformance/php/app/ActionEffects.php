<?php

namespace OxwireOracle;

use Livewire\Attributes\Async;
use Livewire\Attributes\Authorize;
use Livewire\Attributes\Isolate;
use Livewire\Attributes\Js;
use Livewire\Attributes\Json;
use Livewire\Attributes\Renderless;
use Livewire\Attributes\Transition;
use Livewire\Component;

#[Isolate]
final class ActionEffects extends Component
{
    public int $count = 0;

    #[Async]
    #[Authorize('fixture-permitted')]
    #[Transition('forward')]
    public function bump(): int
    {
        return ++$this->count;
    }

    #[Js]
    public function client_bump(): string
    {
        return '$wire.bump()';
    }

    #[Renderless]
    public function quiet(): void
    {
        $this->count += 2;
        $this->transition('backward');
    }

    public function execute(): void
    {
        $this->skipRender();
        $this->js('$wire.bump()');
    }

    #[Json]
    public function read(): int
    {
        return $this->count;
    }

    #[Json]
    public function invalid(): void
    {
        throw \Illuminate\Validation\ValidationException::withMessages(['title' => 'Enter a title.']);
    }

    #[Json]
    public function fail(): void
    {
        throw new \RuntimeException('fixture only');
    }

    #[Json]
    public function not_found(): void
    {
        abort(404);
    }

    #[Json]
    #[Authorize('fixture-denied')]
    public function restricted(): void
    {
        $this->count = -99;
    }

    #[Json]
    public function json_argument(int $amount): int
    {
        return $amount;
    }

    #[Authorize('fixture-denied-action')]
    public function denied_action(): void
    {
        $this->count = -99;
    }

    public function exception($e, $stopPropagation): void
    {
        // Livewire's authorization attribute uses the exception hook to
        // signal a denial back to its JSON dispatch hook.
        if ($e instanceof \Illuminate\Auth\Access\AuthorizationException
            && $e->getMessage() === 'JSON fixture denial') {
            $stopPropagation();
        }
    }

    public function download()
    {
        return response()->streamDownload(static fn () => print('hello'), 'notice.txt', ['Content-Type' => 'text/plain']);
    }

    public function leave(): void
    {
        $this->redirect('/action-effects?landing=1', navigate: true);
    }

    public function render()
    {
        return view('action-effects');
    }
}
