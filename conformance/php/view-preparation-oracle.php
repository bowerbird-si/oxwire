<?php
// Run using the conformance application's pinned vendor directory.
// Captures bodies and delivery shape. Versions and the application-specific URL
// prefix are intentionally not recorded.
$oracle = $argv[1] ?? __DIR__;
$dir = sys_get_temp_dir().'/oxwire-view-oracle-'.bin2hex(random_bytes(6));
register_shutdown_function(function () use ($dir) {
    if (!is_dir($dir)) return;
    $files = new RecursiveIteratorIterator(new RecursiveDirectoryIterator($dir, FilesystemIterator::SKIP_DOTS), RecursiveIteratorIterator::CHILD_FIRST);
    foreach ($files as $file) {
        $file->isDir() ? rmdir($file->getPathname()) : unlink($file->getPathname());
    }
    rmdir($dir);
});
mkdir("$dir/compiled", 0700, true);
putenv("VIEW_COMPILED_PATH=$dir/compiled");
$app = require "$oracle/bootstrap/app.php";
$app->make(Illuminate\Contracts\Console\Kernel::class)->bootstrap();
if (Composer\InstalledVersions::getReference('livewire/livewire') !== '53f6c77b796cd7eb310300875afa877cfdf86bf5') {
    throw new RuntimeException('Use the pinned Livewire 4.4.11 conformance installation');
}
$app->useStoragePath("$dir/storage");
$root="$dir/views";
mkdir("$root/panel",0700,true);
$logic = '<?php new class extends \\Livewire\\Component {};';
file_put_contents("$root/panel/panel.php", $logic);
file_put_contents("$root/panel/panel.blade.php", '<main>Module panel</main>');
file_put_contents("$root/panel/panel.js", "import thing from './thing.js';\nconsole.log(thing);\n");
file_put_contents("$root/panel/panel.css", "main { color: red; }\n");
file_put_contents("$root/panel/panel.global.css", "body { color: black; }\n");
file_put_contents("$root/single.blade.php", $logic . " ?>\n" . <<<'BLADE'
<main>Module panel</main>
<script>
import thing from './thing.js';
console.log(thing);
</script>
<style>
main { color: red; }
</style>
<style global>
body { color: black; }
</style>
@placeholder
<div>Loading</div>
@endplaceholder
BLADE);
app('livewire.finder')->addLocation(viewPath: $root);
foreach (['panel','single'] as $name) {
    $html = app('livewire')->mount($name);
    preg_match('/wire:effects="([^"]+)"/', $html, $matches);
    $effects = json_decode(html_entity_decode($matches[1], ENT_QUOTES), true);
    $bodies = [];
    foreach (['componentJsPath' => '.js','componentCssPath' => '.css','componentGlobalCssPath' => '.global.css'] as $method => $ext) {
        $route = str_replace('{component}', $name, Livewire\Mechanisms\HandleRequests\EndpointResolver::$method());
        $resp = $app->handle(Illuminate\Http\Request::create($route));
        $bodies[$ext] = [$resp->getStatusCode(), $resp->getContent()];
    }
    foreach ($bodies as [$status, $body]) {
        if ($status !== 200) throw new RuntimeException("Asset route failed for {$name}: {$status}");
    }
    $version = $effects['scriptModule'];
    $href = Livewire\Features\SupportJsModules\SupportJsModules::moduleUrl($name, $version);
    $links = Livewire\Features\SupportScriptsAndAssets\SupportScriptsAndAssets::$renderedAssets;
    if (($links['module-preload:'.$href] ?? null) !== '<link rel="modulepreload" href="'.$href.'">') {
        throw new RuntimeException("Missing preload for {$name}");
    }
    $record = [
        'effects' => array_keys($effects),
        'js' => $bodies['.js'][1],
        'scoped' => str_replace('name="'.$name.'"', 'name="{name}"', $bodies['.css'][1]),
        'global' => $bodies['.global.css'][1],
    ];
    if (isset($expected) && $record !== $expected) {
        throw new RuntimeException('Single- and multi-file module output does not match');
    }
    $expected = $record;
}
echo json_encode($expected, JSON_PRETTY_PRINT|JSON_UNESCAPED_SLASHES|JSON_THROW_ON_ERROR), PHP_EOL;
