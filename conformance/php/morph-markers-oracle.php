<?php

use Illuminate\Contracts\Console\Kernel;
use Illuminate\Pagination\LengthAwarePaginator;
use Livewire\Component;
use Livewire\Features\SupportScriptsAndAssets\SupportScriptsAndAssets;
use Livewire\Livewire;

$app = require __DIR__.'/bootstrap/app.php';
$app->make(Kernel::class)->bootstrap();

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

Livewire::component('morph-oracle-parent', MorphOracleParent::class);
Livewire::component('morph-oracle-child', MorphOracleChild::class);
Livewire::component('morph-oracle-lazy', MorphOracleLazy::class);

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

echo json_encode($result, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR), "\n";
