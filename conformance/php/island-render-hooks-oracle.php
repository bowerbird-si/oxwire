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

#[\Livewire\Attributes\Lazy]
final class LazyIslandRenderHook extends Component
{
    public function render(): string
    {
        return <<<'BLADE'
        <main>
            <h1>Loaded root</h1>
            @island(name: 'summary', with: ['label' => 'initial'])
                <b>{{ $label }}</b>
            @endisland
        </main>
        BLADE;
    }

    public function rendered($view, $html): void
    {
        $this->renderIsland('summary', with: ['label' => 'from rendered']);
    }
}

Livewire::component('lazy-island-render-hook', LazyIslandRenderHook::class);
Livewire::flushState();
$placeholder = app('livewire')->mount('lazy-island-render-hook');
if (! preg_match('/wire:snapshot="([^"]+)"/', $placeholder, $matches)
    || ! preg_match('/x-intersect="([^"]+)"/', $placeholder, $intersect)
    || ! preg_match('/^\$wire\.__lazyLoad\(\x27([^\x27]+)\x27\)$/',
        html_entity_decode($intersect[1], ENT_QUOTES | ENT_HTML5), $argument)) {
    throw new LogicException('missing signed lazy placeholder');
}
$snapshot = json_decode(html_entity_decode($matches[1], ENT_QUOTES | ENT_HTML5), true, flags: JSON_THROW_ON_ERROR);
if ($snapshot['memo']['lazyLoaded'] !== false || ! empty($snapshot['memo']['islands'])) {
    throw new LogicException('the placeholder already mounted the island');
}
Livewire::flushState();
[, $effects] = app('livewire')->update($snapshot, [], [['method' => '__lazyLoad', 'params' => [$argument[1]]]]);
if (! str_contains($effects['html'] ?? '', '<h1>Loaded root</h1>')
    || ! str_contains($effects['html'] ?? '', '<b>initial</b>')
    || count($effects['islandFragments'] ?? []) !== 1
    || ! str_contains($effects['islandFragments'][0], '<b>from rendered</b>')) {
    throw new LogicException('lazy resume did not deliver both the root and its newly mounted island fragment');
}

final class IslandSections extends Component
{
    public function render(): string
    {
        return <<<'BLADE'
        <div>
            @island(name: 'define')
                @section('summary', 'defined')
                <b>@yield('summary', 'fallback')</b>
            @endisland
            @island(name: 'read')
                <i>@yield('summary', 'fallback')</i>
            @endisland
        </div>
        BLADE;
    }

    public function refreshSections(): void
    {
        $this->renderIsland('define');
        $this->renderIsland('read');
    }
}

Livewire::component('island-sections', IslandSections::class);
Livewire::flushState();
$html = app('livewire')->mount('island-sections');
if (! str_contains($html, '<i>defined</i>') || ! preg_match('/wire:snapshot="([^"]+)"/', $html, $matches)) {
    throw new LogicException('inline island mount did not share Blade sections');
}
$snapshot = json_decode(html_entity_decode($matches[1], ENT_QUOTES | ENT_HTML5), true, flags: JSON_THROW_ON_ERROR);
Livewire::flushState();
[, $effects] = app('livewire')->update($snapshot, [], [['method' => 'refreshSections', 'params' => []]]);
if (count($effects['islandFragments'] ?? []) !== 2
    || ! str_contains($effects['islandFragments'][0], '<b>defined</b>')
    || ! str_contains($effects['islandFragments'][1], '<i>fallback</i>')) {
    throw new LogicException('selected islands did not render with independent Blade sections');
}
