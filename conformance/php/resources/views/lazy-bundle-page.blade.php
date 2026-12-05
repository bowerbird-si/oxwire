<!doctype html>
<html lang="en">
<head>
    <title>lazy bundle conformance</title>
    @livewireStyles
</head>
<body>
<main data-oxwire-case="lazy-bundle"><div id="bundle-first"><livewire:lazy-value seed="First" wire:key="lazy-first" defer.bundle><em>A</em></livewire:lazy-value></div><div id="bundle-second"><livewire:lazy-value seed="Second" wire:key="lazy-second" defer.bundle><em>B</em></livewire:lazy-value></div></main>
@livewireScripts(['url' => $assetUrl])
</body>
</html>
