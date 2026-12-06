<?php

// In-process check for explicit island requests in Livewire's two render hooks.
use Illuminate\Contracts\Console\Kernel;
use Livewire\Component;
use Livewire\Livewire;

$app = require __DIR__.'/bootstrap/app.php';
$app->make(Kernel::class)->bootstrap();

final class IslandRenderHooks extends Component
{
    public ?bool $earlyStream = null;

    public function render(): string
    {
        return <<<'BLADE'
        <div>
            @island(name: 'summary', with: ['label' => 'initial'])
                <b>{{ $label }}</b>
            @endisland
        </div>
        BLADE;
    }

    public function rendering(): void
    {
        if ($this->earlyStream === true) {
            $this->streamIsland('summary', with: ['label' => 'from rendering']);
        } elseif ($this->earlyStream === false) {
            $this->renderIsland('summary', with: ['label' => 'from rendering']);
        }
    }

    public function rendered($view, $html): void
    {
        if ($this->earlyStream === true) {
            $this->renderIsland('summary', with: ['label' => 'from rendered']);
        } elseif ($this->earlyStream === false) {
            $this->streamIsland('summary', with: ['label' => 'from rendered']);
        }
    }
}

Livewire::component('island-render-hooks', IslandRenderHooks::class);

foreach ([true, false] as $earlyStream) {
    Livewire::flushState();
    $html = app('livewire')->mount('island-render-hooks');
    if (! preg_match('/wire:snapshot="([^"]+)"/', $html, $matches)) {
        throw new LogicException('missing snapshot');
    }
    $snapshot = json_decode(html_entity_decode($matches[1], ENT_QUOTES | ENT_HTML5), true, flags: JSON_THROW_ON_ERROR);
    Livewire::flushState();
    $stream = '';
    ob_start(static function ($chunk) use (&$stream) {
        $stream .= $chunk;
        return '';
    });
    try {
        [, $effects] = app('livewire')->update($snapshot, ['earlyStream' => $earlyStream], []);
    } finally {
        ob_end_flush();
    }

    $frame = json_decode($stream, true, flags: JSON_THROW_ON_ERROR)['body'];
    $streamLabel = $earlyStream ? 'from rendering' : 'from rendered';
    $fragmentLabel = $earlyStream ? 'from rendered' : 'from rendering';
    if ($frame['type'] !== 'island' || ! str_contains($frame['islandFragment'], "<b>$streamLabel</b>")) {
        throw new LogicException("missing island stream $streamLabel");
    }
    if (count($effects['islandFragments'] ?? []) !== 1
        || ! str_contains($effects['islandFragments'][0], "<b>$fragmentLabel</b>")) {
        throw new LogicException("missing island fragment $fragmentLabel");
    }
    if (! str_contains($effects['html'] ?? '', 'mode=skip')) {
        throw new LogicException('explicit island request suppressed the root render');
    }
}
