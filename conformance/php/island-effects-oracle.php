<?php

// Use Livewire's component lifecycle and capture store without an HTTP server.
use Illuminate\Contracts\Console\Kernel;
use Livewire\Features\SupportScriptsAndAssets\SupportScriptsAndAssets;
use Livewire\Livewire;

$app = require __DIR__.'/bootstrap/app.php';
$app->make(Kernel::class)->bootstrap();

function embedded(string $html, string $attribute): array
{
    if (! preg_match("/wire:$attribute=\"([^\"]+)\"/", $html, $matches)) {
        throw new LogicException("missing $attribute");
    }

    return json_decode(html_entity_decode($matches[1], ENT_QUOTES | ENT_HTML5), true, flags: JSON_THROW_ON_ERROR);
}

function keysFor(array $sites): array
{
    static $keys = [];

    return array_map(static function ($key) use (&$keys) {
        return $keys[$key] ??= count($keys);
    }, $sites);
}

function blocks(array $sites): array
{
    return array_map(
        static fn ($key, $html) => [$key, trim($html)],
        keysFor(array_keys($sites)),
        array_values($sites),
    );
}

function capture(array $snapshot, array $effects): array
{
    return [
        'memo' => [
            'scripts' => keysFor($snapshot['memo']['scripts']),
            'assets' => keysFor($snapshot['memo']['assets']),
        ],
        'scripts' => blocks($effects['scripts'] ?? []),
        'assets' => blocks(SupportScriptsAndAssets::getAssets()),
        'fragments' => array_map(static function ($fragment) {
            if (! preg_match('/<p id="(left|right)">([^<]+)<\/p>/', $fragment, $matches)) {
                throw new LogicException('missing island content');
            }

            return $matches[2];
        }, $effects['islandFragments'] ?? []),
    ];
}

Livewire::flushState();
$html = app('livewire')->mount('island-effects');
$snapshot = embedded($html, 'snapshot');
$result = ['mount' => capture($snapshot, embedded($html, 'effects'))];
foreach (['first', 'repeat'] as $phase) {
    Livewire::flushState();
    [$snapshot, $effects] = app('livewire')->update($snapshot, [], [['method' => 'advance', 'params' => []]]);
    $result[$phase] = capture($snapshot, $effects);
}

echo json_encode($result, JSON_PRETTY_PRINT | JSON_THROW_ON_ERROR), "\n";
