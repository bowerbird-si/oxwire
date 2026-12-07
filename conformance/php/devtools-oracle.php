<?php

// Observe default options, source shapes, and the testing helper against the Composer pin.
$dir = sys_get_temp_dir().'/oxwire-devtools-oracle-'.bin2hex(random_bytes(6));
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
$app = require __DIR__.'/bootstrap/app.php';
$app->make(Illuminate\Contracts\Console\Kernel::class)->bootstrap();
if (Composer\InstalledVersions::getReference('livewire/livewire') !== '53f6c77b796cd7eb310300875afa877cfdf86bf5') {
    throw new RuntimeException('Use the pinned Livewire 4.4.11 conformance installation');
}
$app->useStoragePath("$dir/storage");
$root = "$dir/components";
mkdir($root, 0700);
app('livewire.finder')->addNamespace(namespace: 'examples', viewPath: $root);

function runCommand($name, $args) {
    $status = Illuminate\Support\Facades\Artisan::call($name, $args);
    if ($status !== 0) throw new RuntimeException(Illuminate\Support\Facades\Artisan::output());
}

runCommand('make:livewire', ['name' => 'examples::status-card']);
$single = "$root/⚡status-card.blade.php";
$defaultSingle = is_file($single);
file_put_contents($single, "\n<script>\nconsole.log('example');\n</script>\n<style>\ndiv { color: red; }\n</style>\n<style global>\nbody { color: black; }\n</style>\n", FILE_APPEND);
runCommand('make:livewire', ['name' => 'examples::status-card', '--test' => true]);
$testOnly = is_file("$root/⚡status-card.test.php");
runCommand('livewire:convert', ['name' => 'examples::status-card', '--mfc' => true]);
$multi = "$root/⚡status-card/status-card";
$converted = [];
foreach (['view' => 'blade.php', 'js' => 'js', 'css' => 'css', 'global_css' => 'global.css', 'test' => 'test.php'] as $name => $suffix) {
    $converted[$name] = is_file("$multi.$suffix");
}
runCommand('livewire:convert', ['name' => 'examples::status-card', '--sfc' => true]);
$roundTrip = is_file($single) && is_file("$root/⚡status-card.test.php") && !is_file("$multi.blade.php");

#[Livewire\Attributes\Lazy]
class Wp7Lazy extends Livewire\Component
{
    public int $amount = 0;
    public function mount(int $start = 2) { $this->amount = $start + 1; }
    public function placeholder() { return '<section>Waiting</section>'; }
    public function render() { return '<section>Ready: {{ $amount }}</section>'; }
}
$pending = app('livewire')->test(Wp7Lazy::class, ['start' => 2]);
$eager = app('livewire')->withoutLazyLoading()->test(Wp7Lazy::class, ['start' => 5]);

echo json_encode([
    'make' => config('livewire.make_command'),
    'default_single' => $defaultSingle,
    'test_only' => $testOnly,
    'converted' => $converted,
    'round_trip' => $roundTrip,
    'lazy' => [
        'pending' => str_contains($pending->html(), 'Waiting'),
        'pending_amount' => $pending->get('amount'),
        'eager' => str_contains($eager->html(), 'Ready: 6'),
        'eager_amount' => $eager->get('amount'),
    ],
], JSON_PRETTY_PRINT|JSON_UNESCAPED_SLASHES|JSON_THROW_ON_ERROR), PHP_EOL;
