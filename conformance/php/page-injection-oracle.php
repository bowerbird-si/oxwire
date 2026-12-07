<?php

use Illuminate\Contracts\Console\Kernel;
use Illuminate\Foundation\Http\Events\RequestHandled;
use Illuminate\Http\Request;
use Illuminate\Http\Response;
use Livewire\Features\SupportAutoInjectedAssets\SupportAutoInjectedAssets;
use Livewire\Features\SupportScriptsAndAssets\SupportScriptsAndAssets;
use Livewire\Mechanisms\FrontendAssets\FrontendAssets;

$app = require __DIR__.'/bootstrap/app.php';
$app->make(Kernel::class)->bootstrap();
if (Composer\InstalledVersions::getReference('livewire/livewire') !== '53f6c77b796cd7eb310300875afa877cfdf86bf5') {
    throw new RuntimeException('Use the pinned Livewire 4.4.11 conformance installation');
}

$captured = '<style id="captured"></style>';
$preload = '<link rel="modulepreload" href="/fixture.js">';
$inputs = [
    'inline-svg' => '<html><head></head><body><main><svg><title/></svg></main></body></html>',
    'missing-html-end' => '<html><head></head><body><main>Page</main></body>',
    'missing-head-end' => '<html><head><body><main>Page</main></body></html>',
    'headless' => '<html><main>Page</main></html>',
    'headless-quoted-attribute' => '<html title="greater > sign"><main>Page</main></html>',
    'comment-with-nonmatching-tag' => '<!-- <html-example> --><html><main>Page</main></html>',
    'comment-with-matching-tags' => '<!-- <html> </html> </head> </body> --><html><head></head><body>Page</body></html>',
    'headless-comment-with-matching-tags' => '<!-- <html> </html> --><html><main>Page</main></html>',
    'boundary-whitespace-and-case' => "<HTML><head><\v/ HEAD\t><body>Page< / BODY ></html>",
    'uppercase-html-end' => '<HTML><main>Page</main></HTML>',
    'fragment' => '<main>Page</main>',
];

$frontend = $app->make(FrontendAssets::class);
$styles = $frontend::styles()."\n";
$scripts = $frontend::scripts()."\n";
$records = [];
foreach ($inputs as $id => $html) {
    $frontend->hasRenderedStyles = $frontend->hasRenderedScripts = false;
    SupportAutoInjectedAssets::$forceAssetInjection = true;
    SupportScriptsAndAssets::$renderedAssets = ['captured' => $captured, 'preload' => $preload];
    $response = new Response($html, 200, ['Content-Type' => 'text/html']);
    $app['events']->dispatch(new RequestHandled(Request::create('/'), $response));
    $records[$id] = [
        'html' => $html,
        'native' => str_replace([$styles, $scripts], ['[client styles]', '[client script]'], $response->getContent()),
    ];
}

echo json_encode([
    'headAssets' => "$captured\n$preload\n",
    'styles' => '[client styles]',
    'scripts' => '[client script]',
    'cases' => $records,
], JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR), PHP_EOL;
