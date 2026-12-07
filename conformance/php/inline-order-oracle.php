<?php

// In-process oracle for the inline dispatcher (no server or browser).
use Illuminate\Contracts\Console\Kernel;
use Livewire\Component;
use Livewire\Livewire;

$app = require __DIR__.'/bootstrap/app.php';
$app->make(Kernel::class)->bootstrap();

final class OrderLog
{
    public static array $trace = [];
    public static string $last = '';

    public static function note(string $name, string $event, ?string $html = null): void
    {
        self::$trace[] = $html === null ? [$name, $event] : [$name, $event, $html];
    }

    public static function take(): array
    {
        $trace = self::$trace;
        self::$trace = [];
        self::$last = '';
        return $trace;
    }
}

final class OrderParent extends Component
{
    public bool $swapped = false;
    public string $mode = '';

    public function boot(): void { OrderLog::note('parent', 'boot'); }
    public function mount(): void { OrderLog::note('parent', 'mount'); }
    public function hydrate(): void { OrderLog::note('parent', 'hydrate'); }
    public function booted(): void { OrderLog::note('parent', 'booted'); }
    public function swap(): void { $this->swapped = true; }
    public function render()
    {
        OrderLog::note('parent', 'with');
        return view('inline-order-parent');
    }
    public function rendering(): void { OrderLog::note('parent', 'rendering'); }
    public function rendered($view, $html): void { OrderLog::note('parent', 'rendered', $html); }
    public function dehydrate(): void { OrderLog::note('parent', 'dehydrate'); }
}

final class OrderChild extends Component
{
    public string $label = '';
    public string $mode = '';
    public string $seen = '';

    public function boot(): void { OrderLog::note($this->label, 'boot'); }
    public function mount(): void
    {
        OrderLog::note($this->label, 'mount');
        $this->seen = OrderLog::$last;
        if ($this->label === 'discarded') {
            if ($this->mode === 'fail-mount') {
                throw new LogicException('fixture mount failed');
            }
            if ($this->mode === 'skip') {
                $this->skipRender();
            }
        }
    }

    public function booted(): void { OrderLog::note($this->label, 'booted'); }
    public function hydrate(): void { OrderLog::note($this->label, 'hydrate'); }

    public function render()
    {
        OrderLog::note($this->label, 'with');
        if ($this->mode === 'fail-with') {
            throw new LogicException('fixture with failed');
        }
        return view('inline-order-child');
    }
    public function rendering(): void { OrderLog::note($this->label, 'rendering'); }
    public function rendered($view, $html): void { OrderLog::note($this->label, 'rendered', $html); }
    public function dehydrate(): void
    {
        OrderLog::note($this->label, 'dehydrate');
        OrderLog::$last = $this->label;
    }
}

final class OrderLeaf extends Component
{
    public function mount(): void { OrderLog::note('gate', 'mount'); }
    public function render(): string { return '<small>gate</small>'; }
}

Livewire::component('order-parent', OrderParent::class);
Livewire::component('order-child', OrderChild::class);
Livewire::component('order-leaf', OrderLeaf::class);

function snapshot(string $html): array
{
    if (! preg_match('/wire:snapshot="([^"]+)"/', $html, $matches)) {
        throw new LogicException('missing snapshot');
    }
    return json_decode(html_entity_decode($matches[1], ENT_QUOTES | ENT_HTML5), true, flags: JSON_THROW_ON_ERROR);
}

$cases = [];
foreach (['page', 'capture', 'skip', 'fail-mount', 'fail-with'] as $mode) {
    Livewire::flushState();
    try {
        $html = app('livewire')->mount('order-parent', ['mode' => $mode]);
        $snapshot = snapshot($html);
        $cases[$mode] = ['trace' => OrderLog::take(), 'html' => $html, 'snapshot' => $snapshot];
    } catch (Throwable $e) {
        if (! str_contains($e->getMessage(), 'fixture '.substr($mode, 5).' failed')) {
            throw $e;
        }
        $cases[$mode] = ['trace' => OrderLog::take()];
        continue;
    }

    if ($mode === 'page') {
        Livewire::flushState();
        [$snapshot, $effects] = app('livewire')->update($snapshot, [], [['method' => 'swap', 'params' => []]]);
        $cases['update'] = ['trace' => OrderLog::take(), 'html' => $effects['html'], 'snapshot' => $snapshot];
    }
}
echo json_encode($cases, JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR).PHP_EOL;
