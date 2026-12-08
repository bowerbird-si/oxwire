<?php

use Illuminate\Contracts\Console\Kernel;
use Illuminate\Pagination\LengthAwarePaginator;
use Livewire\Component;
use Livewire\Features\SupportPageComponents\SupportPageComponents;
use Livewire\Features\SupportScriptsAndAssets\SupportScriptsAndAssets;
use Livewire\Livewire;

$app = require __DIR__.'/bootstrap/app.php';
$app->make(Kernel::class)->bootstrap();
app('view')->addNamespace('morph-vendor-pagination', __DIR__.'/vendor/livewire/livewire/src/Features/SupportPagination/views');

final class MorphOracleParent extends Component
{
    public bool $changed = false;

    public function advance(): void
    {
        $this->changed = true;
        $this->renderIsland('probe');
    }

    public function with(): array
    {
        return ['trusted' => new \Illuminate\Support\HtmlString('<b>I</b>')];
    }

    public function render()
    {
        return view('morph-oracle-parent', ['rows' => new LengthAwarePaginator([1], 2, 1, 1)]);
    }
}

final class MorphOracleChild extends Component
{
    public function render() { return view('morph-oracle-child'); }
}

final class MorphOracleLazy extends Component
{
    public function placeholder(): string { return '<article id="lazy"></article>'; }
    public function render() { return view('morph-oracle-lazy'); }
}

final class MorphOracleScope extends Component
{
    public function render() { return view('morph-oracle-scope'); }
}

final class MorphOraclePagination extends Component
{
    public int $page = 1;

    public function advance(): void { $this->page = 2; }

    public function render()
    {
        return view('morph-oracle-bundled-pagination', [
            'numbered' => new LengthAwarePaginator([$this->page], 2, 1, $this->page),
            'simple' => new \Illuminate\Pagination\Paginator($this->page === 1 ? [1, 2] : [2], 1, $this->page),
        ]);
    }
}

final class MorphOracleIncludes extends Component
{
    public function refreshProbe(): void { $this->renderIsland('includes'); }

    public function render() { return view('morph-oracle-includes'); }
}

final class MorphOracleNamedSlots extends Component
{
    public function render() { return view('morph-oracle-named-slots'); }
}

final class MorphOracleSlotReceiver extends Component
{
    public function placeholder(): string { return '<article></article>'; }
    public function render() { return view('morph-oracle-slot-receiver'); }
}

final class MorphOracleWhitespaceSlots extends Component
{
    public function render() { return view('morph-oracle-whitespace-slots'); }
}

final class MorphOracleLayoutPage extends Component
{
    public function render() { return view('morph-oracle-layout-page')->layout('morph-oracle-layout-slots'); }
}

final class MorphOracleEffects extends Component
{
    public static string $source;

    public function render() { return static::$source; }
}

Livewire::component('morph-oracle-whitespace-slots', MorphOracleWhitespaceSlots::class);
Livewire::component('morph-oracle-layout-page', MorphOracleLayoutPage::class);
Livewire::component('morph-oracle-effects', MorphOracleEffects::class);
Livewire::component('morph-oracle-parent', MorphOracleParent::class);
Livewire::component('morph-oracle-child', MorphOracleChild::class);
Livewire::component('morph-oracle-lazy', MorphOracleLazy::class);
Livewire::component('morph-oracle-scope', MorphOracleScope::class);
Livewire::component('morph-oracle-pagination', MorphOraclePagination::class);
Livewire::component('morph-oracle-includes', MorphOracleIncludes::class);
Livewire::component('morph-oracle-named-slots', MorphOracleNamedSlots::class);
Livewire::component('morph-oracle-slot-receiver', MorphOracleSlotReceiver::class);

function attribute(string $html, string $name): string
{
    if (! preg_match('/ '.preg_quote($name, '/').'="([^"]*)"/', $html, $matches)) {
        throw new LogicException("missing $name");
    }
    return html_entity_decode($matches[1], ENT_QUOTES | ENT_HTML5);
}

function output(string $html, string $name): string
{
    if (! preg_match('/<output id="'.preg_quote($name, '/').'">(.*?)<\/output>/s', $html, $matches)) {
        throw new LogicException("missing $name");
    }
    return $matches[1];
}

function slotBytes(string $html): array
{
    preg_match_all('/<!--\[if FRAGMENT:name=([^|]+)\|type=slot[^\]]*\]><!\[endif\]-->(.*?)<!--\[if ENDFRAGMENT:[^\]]*\]><!\[endif\]-->/s', $html, $matches, PREG_SET_ORDER);
    return array_map(static fn ($match) => [$match[1], $match[2]], $matches);
}

function slotState(string $html, array $snapshot): array
{
    return [
        'fragments' => slotBytes($html),
        'memo' => isset($snapshot['memo']['slots']) ? array_column($snapshot['memo']['slots'], 'name') : null,
    ];
}

function slotChild(string $html, string $key): string
{
    preg_match('/<article [^>]*wire:key="'.preg_quote($key, '/').'"[^>]*>.*?<\/article>/s', $html, $match);
    return $match[0] ?? throw new LogicException("missing $key mount");
}

function transportIndependent(string $html): string
{
    $html = preg_replace('/ (?:wire:(?:snapshot|effects|id|name)|x-init)="[^"]*"/', '', $html);
    return preg_replace('/(\|(?:id|parent|token)=)[^|\]]+/', '$1*', $html);
}

function childHints(array $snapshot): array
{
    return array_keys($snapshot['memo']['children']);
}

Livewire::flushState();
$html = app('livewire')->mount('morph-oracle-parent');
$snapshot = json_decode(attribute($html, 'wire:snapshot'), true, flags: JSON_THROW_ON_ERROR);
$lazy = strstr($html, '<article ');
$lazySnapshot = json_decode(attribute($lazy, 'wire:snapshot'), true, flags: JSON_THROW_ON_ERROR);
preg_match("/__lazyLoad\('([^']+)'\)/", attribute($lazy, 'x-init'), $lazyCall);

Livewire::flushState();
[$sameSnapshot, $same] = app('livewire')->update($snapshot, [], []);
Livewire::flushState();
[$changedSnapshot, $changed] = app('livewire')->update($sameSnapshot, [], [['method' => 'advance', 'params' => []]]);
Livewire::flushState();
[, $resume] = app('livewire')->update($lazySnapshot, [], [['method' => '__lazyLoad', 'params' => [$lazyCall[1]]]]);

$result = [
    'mount' => [
        'html' => transportIndependent($html),
        'structure' => output($html, 'structure'),
        'pagination' => output($html, 'pagination-probe'),
        'island' => output($html, 'island-probe'),
        'slots' => slotBytes($html),
        'wire' => output($html, 'wire-probe'),
        'scripts' => array_values(json_decode(attribute(strstr($html, '<section '), 'wire:effects'), true, flags: JSON_THROW_ON_ERROR)['scripts']),
        'children' => childHints($snapshot),
    ],
    'same' => [
        'html' => transportIndependent($same['html']),
        'structure' => output($same['html'], 'structure'),
        'pagination' => output($same['html'], 'pagination-probe'),
        'children' => childHints($sameSnapshot),
    ],
    'update' => [
        'html' => transportIndependent($changed['html']),
        'structure' => output($changed['html'], 'structure'),
        'slots' => slotBytes(implode('', $changed['slotFragments'])),
        'slotFragments' => array_map('transportIndependent', $changed['slotFragments']),
        'islandFragments' => array_map('transportIndependent', $changed['islandFragments']),
        'island' => output($changed['islandFragments'][0], 'island-probe'),
        'children' => childHints($changedSnapshot),
    ],
    'resume' => [
        'html' => transportIndependent($resume['html']),
        'slots' => slotBytes($resume['html']),
        'assets' => array_values(SupportScriptsAndAssets::getAssets()),
    ],
];

// Blade strips comments before it tokenizes custom directives. With no
// separating whitespace, @assets is literal after @endscript.
foreach (['adjacent' => '', 'separated' => ' '] as $name => $separator) {
    $source = '<main>@script<script>A</script>@endscript{{-- separator --}}'.$separator.'@assets<style>B</style></main>';
    $compiled = app('blade.compiler')->compileString($source);
    $result['assetDirectiveIsLiteral'][$name] = str_contains($compiled, '@assets');
}
if ($result['assetDirectiveIsLiteral'] !== ['adjacent' => true, 'separated' => false]) {
    throw new LogicException('unexpected custom directive boundary');
}

$raw = new \Illuminate\View\ComponentAttributeBag(['wire:model.live' => 'x"<&']);
$result['wireRaw'] = [$raw->wire('model')->toHtml(), (string) $raw->wire('model')];

// Keep the same component, layout and host templates for plain and
// wrapped renders. Only the component's own condition may emit markers.
foreach ([false, true] as $mounted) {
    Livewire::flushState();
    $component = $mounted ? app('livewire')->mount('morph-oracle-scope') : '';
    $key = $mounted ? 'wrapped' : 'plain';
    $result['scope'][$key] = [
        'host' => transportIndependent(view('morph-oracle-host', ['mounted' => $mounted])->render()),
        'layout' => transportIndependent(view('morph-oracle-layout', ['slot' => new \Illuminate\Support\HtmlString(trim($component))])->render()),
    ];
}

// A lazy mount's placeholder runs before the component's render hook.
config(['livewire.component_placeholder' => 'morph-oracle-placeholder']);
Livewire::flushState();
$placeholder = app('livewire')->mount('morph-oracle-scope', ['defer' => true]);
$result['scope']['placeholder'] = output($placeholder, 'pending');
config(['livewire.component_placeholder' => null]);

Livewire::flushState();
$pagination = app('livewire')->mount('morph-oracle-pagination');
$paginationSnapshot = json_decode(attribute($pagination, 'wire:snapshot'), true, flags: JSON_THROW_ON_ERROR);
Livewire::flushState();
[, $paginationUpdate] = app('livewire')->update($paginationSnapshot, [], [['method' => 'advance', 'params' => []]]);
foreach (['mount' => $pagination, 'update' => $paginationUpdate['html']] as $phase => $body) {
    $result['bundledPagination'][$phase] = [
        'tailwind' => output($body, 'numbered-tailwind'),
        'simpleBootstrap' => output($body, 'simple-bootstrap'),
    ];
}

Livewire::flushState();
$includes = app('livewire')->mount('morph-oracle-includes', ['data-label' => 'from-tag']);
$includesSnapshot = json_decode(attribute($includes, 'wire:snapshot'), true, flags: JSON_THROW_ON_ERROR);
Livewire::flushState();
[, $includesUpdate] = app('livewire')->update($includesSnapshot, [], [['method' => 'refreshProbe', 'params' => []]]);
$result['includes'] = [
    'component' => output($includes, 'root-include'),
    'inlineIsland' => output($includes, 'island-include'),
    'selectedIsland' => output($includesUpdate['islandFragments'][0], 'island-include'),
];

Livewire::flushState();
$named = app('livewire')->mount('morph-oracle-named-slots');
$namedSnapshot = json_decode(attribute($named, 'wire:snapshot'), true, flags: JSON_THROW_ON_ERROR);
$lazyNamed = substr($named, strrpos($named, '<article '));
$lazyNamedSnapshot = json_decode(attribute($lazyNamed, 'wire:snapshot'), true, flags: JSON_THROW_ON_ERROR);
preg_match("/__lazyLoad\('([^']+)'\)/", attribute($lazyNamed, 'x-init'), $lazyNamedCall);
Livewire::flushState();
[, $namedUpdate] = app('livewire')->update($namedSnapshot, [], []);
Livewire::flushState();
[, $lazyNamedResume] = app('livewire')->update($lazyNamedSnapshot, [], [['method' => '__lazyLoad', 'params' => [$lazyNamedCall[1]]]]);
$result['namedSlotCollision'] = [
    'mount' => slotBytes($named),
    'retained' => slotBytes(implode('', $namedUpdate['slotFragments'])),
    'lazyResume' => slotBytes($lazyNamedResume['html']),
];

foreach (['marked' => true, 'clean' => false] as $mode => $markers) {
    config(['livewire.inject_morph_markers' => $markers]);
    Livewire::flushState();
    // Blade's dynamic resolver does not look in Livewire's registry. Use Livewire's
    // own dynamic tag in the fixture as the slot oracle for Oxblade's additional dispatch path.
    $resolved = static fn ($html) => str_contains($html, 'wire:name="morph-oracle-slot-receiver"');
    foreach ([
        'text' => '>  text  </x-dynamic-component>',
        'empty' => '></x-dynamic-component>',
        'absent' => ' />',
    ] as $case => $tail) {
        try {
            // The mode comment gives the temporary view its own cache key even
            // when render throws before Blade can delete the cached view.
            $html = \Illuminate\Support\Facades\Blade::render(
                '{{-- '.$mode.' --}}<x-dynamic-component :component="$target"'.$tail,
                ['target' => 'morph-oracle-slot-receiver'],
                deleteCachedView: true,
            );
            if (! $resolved($html)) {
                throw new LogicException('Blade dynamic target unexpectedly resolved without Livewire');
            }
            $result['bladeDynamicLivewireTarget'][$mode][$case] = 'mounted';
        } catch (\Illuminate\View\ViewException $error) {
            if (! str_contains($error->getMessage(), 'Unable to locate a class or view for component [morph-oracle-slot-receiver].')) {
                throw $error;
            }
            $result['bladeDynamicLivewireTarget'][$mode][$case] = 'unresolved';
        } finally {
            Livewire::flushState();
        }
    }
    // Compiled views are cached per path, so recompile both fixture views
    // under the current marker setting before rendering them.
    foreach (['morph-oracle-whitespace-slots', 'morph-oracle-slot-receiver'] as $fixture) {
        app('blade.compiler')->compile(app('view.finder')->find($fixture));
    }
    $whitespace = app('livewire')->mount('morph-oracle-whitespace-slots');
    $parent = json_decode(attribute($whitespace, 'wire:snapshot'), true, flags: JSON_THROW_ON_ERROR);
    Livewire::flushState();
    [, $retained] = app('livewire')->update($parent, [], []);

    foreach (['absent', 'empty', 'paired', 'spaces', 'newline', 'nbsp', 'padded', 'mixed', 'duplicate',
        'dynamic-text', 'dynamic-empty', 'dynamic-absent'] as $key) {
        $child = slotChild($whitespace, $key);
        $pending = slotChild($whitespace, $key.'-lazy');
        $snapshot = json_decode(attribute($child, 'wire:snapshot'), true, flags: JSON_THROW_ON_ERROR);
        $pendingSnapshot = json_decode(attribute($pending, 'wire:snapshot'), true, flags: JSON_THROW_ON_ERROR);
        $retainedSlots = static function (array $childSnapshot) use ($retained): array {
            $id = $childSnapshot['memo']['id'];
            if (! str_contains($retained['html'], 'wire:id="'.$id.'"')) {
                throw new LogicException("missing retained child $id");
            }
            return slotBytes(implode('', array_filter(
                $retained['slotFragments'] ?? [],
                static fn ($html) => str_contains($html, '|id='.$id.'|'),
            )));
        };

        preg_match("/__lazyLoad\('([^']+)'\)/", attribute($pending, 'x-init'), $call);
        Livewire::flushState();
        [$resumedSnapshot, $resumed] = app('livewire')->update(
            $pendingSnapshot, [], [['method' => '__lazyLoad', 'params' => [$call[1]]]],
        );
        $result['slotWhitespace'][$mode][$key] = [
            'mount' => slotState($child, $snapshot),
            'retained' => $retainedSlots($snapshot),
            'pending' => slotState($pending, $pendingSnapshot),
            'retainedPending' => $retainedSlots($pendingSnapshot),
            'lazyResume' => slotState($resumed['html'], $resumedSnapshot),
        ];
    }
}

config(['livewire.inject_morph_markers' => true]);
Livewire::flushState();
$page = null;
$layout = SupportPageComponents::interceptTheRenderOfTheComponentAndRetreiveTheLayoutConfiguration(
    function () use (&$page) { $page = app('livewire')->mount('morph-oracle-layout-page'); },
);
$result['layoutSlots'] = transportIndependent(
    trim(SupportPageComponents::renderContentsIntoLayout($page, $layout)),
);

// Use exactly the same unpadded source as the Oxwire test.
foreach (['marked' => true, 'clean' => false] as $mode => $markers) {
    config(['livewire.inject_morph_markers' => $markers]);
    foreach (['lf', 'crlf'] as $name) {
        Livewire::flushState();
        $source = file_get_contents(__DIR__."/../../crates/oxwire/tests/effect-views/$name.blade.html");
        // Laravel caches inline Blade views by the hash of the source.
        // Expire the compiled view without changing either engine's input.
        $view = \Livewire\Drawer\Utils::generateBladeView($source);
        $compiler = app('blade.compiler');
        $compiler->compile($view->getPath());

        MorphOracleEffects::$source = $source;
        $html = app('livewire')->mount('morph-oracle-effects');
        $effects = json_decode(attribute($html, 'wire:effects'), true, flags: JSON_THROW_ON_ERROR);
        $result['effectBoundaries'][$mode][$name] = [
            'html' => transportIndependent($html),
            'scripts' => array_values($effects['scripts']),
            'assets' => array_values(SupportScriptsAndAssets::getAssets()),
        ];
    }
}

foreach ([1.0, -0.0, 0.0001, 0.00001, 1e13, 1e14, 9.999999999999999e13, 1.23456789012345, 1.23456789012345e14, 1.23456789012345e-7] as $value) {
    $bag = new \Illuminate\View\ComponentAttributeBag(['wire:probe.01' => $value]);
    $result['wireFloats'][] = [$value, $bag->wire('probe')->toString()];
}
foreach ([
    ['01', ['1', 1, 1.0, ' 1 ', '1e0', true, false, null, '1x']],
    ['01.live.0', ['live', 'LIVE', '0', 0]],
    ['9007199254740993', ['9007199254740992', 9007199254740992, 9007199254740992.0]],
    ['9223372036854775808', ['9223372036854775809', '9.223372036854775808e18', PHP_INT_MAX]],
    ['1e999', ['1e999', '2e999']],
] as [$modifiers, $needles]) {
    $bag = new \Illuminate\View\ComponentAttributeBag(['wire:probe.'.$modifiers => 1.0]);
    $wire = $bag->wire('probe');
    $result['wireModifiers'][] = [$modifiers, $needles, array_map($wire->hasModifier(...), $needles)];
}

echo json_encode($result, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_PRESERVE_ZERO_FRACTION | JSON_THROW_ON_ERROR), "\n";
