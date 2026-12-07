<!doctype html>
<html lang="en">
<head>
    <title>Island effects conformance</title>
    @livewireStyles
</head>
<body>
<main data-oxwire-case="island-effects">@livewire('island-effects', [], key('island-effects-fixture'))</main>
<output id="script-runs"></output>
@livewireScripts(['url' => $assetUrl])
</body>
</html>
