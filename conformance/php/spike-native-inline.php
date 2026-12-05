<?php

// In-process Livewire 4.4.11 oracle using the existing app and Blade views.
// Run composer install in conformance/php, then php conformance/php/spike-native-inline.php.
use Illuminate\Contracts\Console\Kernel;
use Livewire\Component;
use Livewire\Livewire;

$app = require __DIR__.'/bootstrap/app.php';
$app->make(Kernel::class)->bootstrap();

final class InlineSpikeLog
{
    public static array $events = [];

    public static function rendered(string $who, string $html): void
    {
        self::$events[] = $who.':rendered:once='.(str_contains($html, '<b>once</b>') ? 'true' : 'false');
    }
}

final class InlineSpikeParent extends Component
{
    public bool $swapped = false;
    public string $mode = 'plain';

    public function swap(): void { $this->swapped = true; }
    public function render() { return view('inline-spike-parent'); }
    public function rendered($view, $html): void { InlineSpikeLog::rendered('parent', $html); }
    public function dehydrate(): void { InlineSpikeLog::$events[] = 'parent:dehydrate'; }
}

final class InlineSpikeChild extends Component
{
    public string $label = '';
    public string $mode = 'plain';

    public function mount(): void
    {
        InlineSpikeLog::$events[] = $this->label.':mount:start';
        usleep(20_000);
        InlineSpikeLog::$events[] = $this->label.':mount:end';
        if ($this->label === 'discarded') {
            if ($this->mode === 'error') {
                throw new LogicException('spike mount error');
            }
            if ($this->mode === 'skip') {
                $this->skipRender();
            }
        }
    }

    public function render() { return view('inline-spike-child'); }
    public function rendered($view, $html): void { InlineSpikeLog::rendered($this->label, $html); }
    public function dehydrate(): void { InlineSpikeLog::$events[] = $this->label.':dehydrate'; }
}

Livewire::component('inline-spike-parent', InlineSpikeParent::class);
Livewire::component('inline-spike-child', InlineSpikeChild::class);

function snapshot(string $html): array
{
    if (! preg_match('/wire:snapshot="([^"]+)"/', $html, $matches)) {
        throw new LogicException('missing snapshot');
    }
    return json_decode(html_entity_decode($matches[1], ENT_QUOTES | ENT_HTML5), true, flags: JSON_THROW_ON_ERROR);
}

function show(string $step, string $html, array $children): void
{
    echo json_encode([
        'step' => $step,
        'markup' => trim(preg_replace('/\s+(wire:snapshot|wire:effects)="[^"]*"/', '', $html)),
        'children' => $children,
        'hooks' => InlineSpikeLog::$events,
    ], JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR).PHP_EOL;
    InlineSpikeLog::$events = [];
}

$html = app('livewire')->mount('inline-spike-parent');
$before = snapshot($html);
show('page', $html, $before['memo']['children']);

Livewire::flushState();
[$after, $effects] = app('livewire')->update($before, [], [['method' => 'swap', 'params' => []]]);
show('update', $effects['html'], $after['memo']['children']);

Livewire::flushState();
$html = app('livewire')->mount('inline-spike-parent', ['mode' => 'skip']);
show('skip', $html, snapshot($html)['memo']['children']);

Livewire::flushState();
$html = app('livewire')->mount('inline-spike-parent', ['mode' => 'capture']);
show('cross-view-capture', $html, snapshot($html)['memo']['children']);

Livewire::flushState();
try {
    app('livewire')->mount('inline-spike-parent', ['mode' => 'error']);
    throw new LogicException('error fixture did not fail');
} catch (Throwable $e) {
    if (! str_contains($e->getMessage(), 'spike mount error')) {
        throw $e;
    }
    show('error', '', []);
}
