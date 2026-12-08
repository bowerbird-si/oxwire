<?php

// Record the pinned Livewire root splicer's output without a browser or server.
use Livewire\Drawer\Utils;

require __DIR__.'/vendor/autoload.php';

$cases = [];
foreach ([
    '<section><div class=></div></section>',
    '<section><div class= ></div></section>',
    '<section class=><div data-label=a=b></div></section>',
] as $html) {
    $cases[] = [
        'input' => $html,
        'output' => Utils::insertAttributesIntoHtmlRoot($html, ['wire:id' => 'example']),
    ];
}
echo json_encode($cases, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR)."\n";
