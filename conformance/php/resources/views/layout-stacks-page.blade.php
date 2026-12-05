<!doctype html>
<html lang="en">
<head><title>Layout stacks conformance</title>@livewireStyles</head>
<body>
<main data-oxwire-case="layout-stacks">@push('fixture')before;@endpush
@livewire('layout-stack', ['label' => 'one'], key('first-stack'))
@push('fixture')after;@endpush
@livewire('layout-stack', ['label' => 'two'], key('second-stack'))
<output id="layout-stack">@stack('fixture')</output></main>
@livewireScripts(['url' => $assetUrl])
</body>
</html>
