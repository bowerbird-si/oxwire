<!doctype html>
<html lang="en">
<head>
    <title>lazy conformance</title>
    @livewireStyles
</head>
<body>
<main data-oxwire-case="lazy"><livewire:lazy-value seed="Deferred" wire:key="lazy-fixture" lazy="on-load"><em id="lazy-slot">From the parent</em></livewire:lazy-value></main>
@livewireScripts(['url' => $assetUrl])
</body>
</html>
