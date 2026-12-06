<!doctype html>
<html lang="en">
<head>
    <title>Request follow-ups</title>
    @livewireStyles(['nonce' => 'fixture-runtime'])
</head>
<body>
<main data-oxwire-case="request-followups"><livewire:request-followups lazy="on-load" wire:key="request-followups-fixture" /></main>
@if ($fallback)
    @livewireScriptConfig(['nonce' => 'fixture-runtime'])
    <script src="/fixture/runtime.js" nonce="fixture-runtime"></script>
    <script nonce="fixture-runtime">window.Livewire.start();</script>
@else
    @livewireScripts(['nonce' => 'fixture-runtime'])
@endif
</body>
</html>
