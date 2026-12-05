<!doctype html>
<html lang="en">
<head>
    <title>Blade effects conformance</title>
    @livewireStyles
</head>
<body>
<main data-oxwire-case="blade-effects">@livewire('blade-effects', [], key('blade-effects-fixture'))</main>
<output id="script-runs"></output>
@livewireScripts(['url' => $assetUrl])
</body>
</html>
