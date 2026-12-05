<!doctype html>
<html lang="nl">
<head><title>{{ $title }}</title>
@livewireStyles
</head>
<body>
<h1>{{ $heading }}</h1>
<main data-oxwire-case="page-context">{{ $slot }}</main>
@livewireScripts(['url' => config('livewire.csp_safe') ? '/fixture-assets/livewire.csp.min.js' : '/fixture-assets/livewire.min.js'])
</body>
</html>
