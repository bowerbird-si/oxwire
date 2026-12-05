<!doctype html>
<html lang="en">
<head>
    <title>Checkout conformance</title>
    @livewireStyles
</head>
<body>
<main data-oxwire-case="checkout">@livewire('checkout', [], key('checkout-fixture'))</main>
@livewireScripts(['url' => $assetUrl])
</body>
</html>
