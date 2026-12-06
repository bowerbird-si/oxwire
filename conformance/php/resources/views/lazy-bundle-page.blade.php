<!doctype html>
<html lang="en">
<head>
    <title>lazy bundle conformance</title>
    @livewireStyles
</head>
<body>
<main data-oxwire-case="lazy-bundle"><div id="bundle-first"><livewire:lazy-value seed="First" wire:key="lazy-first" defer.bundle><em>A</em></livewire:lazy-value></div><div id="bundle-second"><livewire:lazy-value seed="Second" wire:key="lazy-second" defer.bundle><em>B</em></livewire:lazy-value></div><div id="falsy-flags"><livewire:nesting-child :seed="7" wire:key="falsy-flags" data-level="1" :lazy="0" :defer="'0'" :lazy.bundle="''" :defer.bundle="[]" /></div></main>
@livewireScripts(['url' => $assetUrl])
</body>
</html>
