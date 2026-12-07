<?php

use Illuminate\Contracts\Console\Kernel;
use Illuminate\Filesystem\Filesystem;

$app = require __DIR__.'/bootstrap/app.php';
$public = tempnam(sys_get_temp_dir(), 'oxwire-page-assets-');
unlink($public);
mkdir($public, 0700);
$app->usePublicPath($public);

try {
    $kernel = $app->make(Kernel::class);
    $kernel->bootstrap();
    if ($kernel->call('livewire:publish', ['--assets' => true]) !== 0) {
        throw new RuntimeException($kernel->output());
    }

    $published = [];
    foreach (['livewire.min.js', 'livewire.csp.min.js', 'manifest.json'] as $name) {
        $path = $public.'/vendor/livewire/'.$name;
        if (!is_file($path)) {
            throw new RuntimeException('Missing published asset: '.$name);
        }
        $published[$name] = hash_file('sha384', $path);
    }
    echo json_encode($published, JSON_PRETTY_PRINT | JSON_THROW_ON_ERROR)."\n";
} finally {
    (new Filesystem)->deleteDirectory($public);
}
