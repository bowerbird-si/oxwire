<!doctype html>
<html lang="en">
<head>
    <title>uploads conformance</title>
    @livewireStyles
</head>
<body>
<main data-oxwire-case="uploads-s3">@livewire('uploads', [], key('uploads-fixture'))</main>
@livewireScripts(['url' => $assetUrl])
</body>
</html>
