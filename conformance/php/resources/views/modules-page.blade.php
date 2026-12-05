<!doctype html>
<html lang="en">
<head>
    <title>action-effects conformance</title>
    @livewireStyles
</head>
<body>
<main data-oxwire-case="modules">@livewire('fixture::module-panel', [], key('modules-fixture'))</main>
<span id="module-outside">Outside</span>
@livewireScripts(['url' => $assetUrl])
</body>
</html>
