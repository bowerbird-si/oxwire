<!doctype html>
<html lang="en">
<head>
<title>{{ $title }}</title>
@vite(["resources/page-effects.js", "resources/page-effects.css"])
@livewireStyles(['nonce' => 'fixture-page-effects'])
</head>
<body>
<h1>{{ $heading }}</h1>
<main data-oxwire-case="page-effects">@yield('demo')</main>
<div id="teleport-target"></div>
<output id="script-effect"></output>
@persist('fixture-counter')<p id="persisted">Original node</p>@endpersist
<a id="navigate-effects" href="/page-effects-next" wire:navigate>Next</a>
@assets
<style id="ordinary-asset">#persisted { color: rgb(5, 6, 7) }</style>
@endassets
@livewireScripts(['nonce' => 'fixture-page-effects'])
</body>
</html>
