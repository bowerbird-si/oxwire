<!doctype html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <title>Counter conformance</title>
    @livewireStyles
</head>
<body>
<main data-oxwire-case="counter">@livewire('counter', [], key('counter-fixture'))</main>
@livewireScripts(['url' => $assetUrl])
</body>
</html>
