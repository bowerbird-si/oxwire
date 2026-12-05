<!doctype html>
<html lang="en">
<head>
    <title>Cart conformance</title>
    @livewireStyles
</head>
<body>
<main data-oxwire-case="cart">@livewire('cart', [], key('cart-fixture'))</main>
@livewireScripts(['url' => $assetUrl])
</body>
</html>
