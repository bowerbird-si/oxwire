<?php

use Composer\InstalledVersions;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Route;
use OxwireOracle\OracleServiceProvider;

foreach (['/island-effects' => 'island-effects-page', '/islands-inline' => 'islands-inline-page', '/layout-stacks' => 'layout-stacks-page', '/blade-effects' => 'blade-effects-page', '/streaming' => 'streaming-page', '/uploads' => 'uploads-page', '/uploads-s3' => 'uploads-s3-page', '/modules' => 'modules-page', '/pagination-local' => 'pagination-local-page', '/pagination' => 'pagination-page', '/model' => 'model-page', '/legacy' => 'legacy-page', '/lazy-bundle' => 'lazy-bundle-page', '/lazy' => 'lazy-page', '/slots' => 'slots-page', '/modelable' => 'modelable-page', '/reactivity' => 'reactivity-page', '/nesting' => 'nesting-page', '/events' => 'events-page', '/action-effects' => 'action-effects-page', '/counter' => 'page', '/lifecycle' => 'lifecycle-page', '/preferences' => 'preferences-page', '/checkout' => 'checkout-page', '/cart' => 'cart-page'] as $path => $template) {
    Route::get($path, static function (Request $request) use ($template) {
        $bundle = $request->query('bundle', 'normal');
        abort_unless(in_array($bundle, ['normal', 'csp'], true), 404);
        $csp = $bundle === 'csp' || $request->cookie('fixture_bundle') === 'csp' && !$request->has('bundle');
        if ($template === 'cart-page') {
            // Each bundle starts the cache scenario with an empty fixture store.
            Illuminate\Support\Facades\Cache::flush();
        }
        config(['livewire.csp_safe' => $csp]);

        $response = response()->view($template, [
            'assetUrl' => $csp ? '/fixture-assets/livewire.csp.min.js' : '/fixture-assets/livewire.min.js',
        ]);

        $response->cookie('fixture_bundle', $csp ? 'csp' : 'normal');
        return $csp
            ? $response->header('Content-Security-Policy', "script-src 'self'; object-src 'none'; base-uri 'none'")
            : $response;
    });
}

if (getenv('OXWIRE_ORACLE_CASE') === 'page-context') {
    \Livewire\Livewire::setUpdateRoute(static fn ($handle) => Route::post('/fixture/actions', $handle)
        ->middleware(['web', \OxwireOracle\PageContextMiddleware::class.':update']));
    \Livewire\Livewire::setPersistentMiddleware([\OxwireOracle\PageContextMiddleware::class]);
    Route::get('/fixture/default-update', static fn () =>
        \Livewire\Mechanisms\HandleRequests\EndpointResolver::updatePath());
}

if (getenv('OXWIRE_ORACLE_CASE') === 'request-followups') {
    \Livewire\Livewire::setUpdateRoute(static fn ($handle) => Route::post('/{tenant}/fixture/actions', $handle)
        ->middleware(\OxwireOracle\RequestFollowupsMiddleware::class.':update'));
    \Livewire\Livewire::setScriptRoute(static fn ($handle) => Route::get('/fixture/runtime.js', $handle)
        ->middleware(\OxwireOracle\RequestFollowupsMiddleware::class.':script'));
    Route::get('/fixture/default-update', static fn () =>
        \Livewire\Mechanisms\HandleRequests\EndpointResolver::updatePath());

    Route::get('/{tenant}/request-followups', static function (Request $request) {
        config(['livewire.csp_safe' => $request->query('bundle') === 'csp']);
        \Illuminate\Support\Facades\URL::defaults(['tenant' => $request->route('tenant')]);
        return response()->view('request-followups-page', ['fallback' => $request->query('script') === 'config'])
            ->cookie('fixture_bundle', config('livewire.csp_safe') ? 'csp' : 'normal')
            ->header('Content-Security-Policy', "script-src 'nonce-fixture-runtime'".
                (config('livewire.csp_safe') ? "" : " 'unsafe-eval'")."; object-src 'none'; base-uri 'none'");
    });
}

if (getenv('OXWIRE_ORACLE_CASE') === 'page-effects') {
    Route::livewire('/page-effects', 'page-effects')->middleware(\OxwireOracle\PageEffectsBundle::class);
    Route::get('/page-effects-next', static fn () => view('page-effects-next'))
        ->middleware(\OxwireOracle\PageEffectsBundle::class);
    Route::get('/build/page-effects.js', static fn () => response('/* fixture module */', 200, ['Content-Type' => 'text/javascript']));
    Route::get('/build/page-effects.css', static fn () => response('/* fixture stylesheet */', 200, ['Content-Type' => 'text/css']));
}

Route::livewire('/page-context/{entry}/{amount}', 'page-context')
    ->middleware([
        \OxwireOracle\PageLocale::class,
        \OxwireOracle\PageContextMiddleware::class.':path',
        \OxwireOracle\PageContextMiddleware::class.':entry',
    ]);

Route::get('/fixture-assets/{file}', static function (string $file) {
    abort_unless(in_array($file, ['livewire.min.js', 'livewire.csp.min.js'], true), 404);

    return response()->file(InstalledVersions::getInstallPath('livewire/livewire').'/dist/'.$file, [
        'Content-Type' => 'text/javascript',
    ]);
});

Route::get('/fixture-provenance', static fn () => [
    'php' => PHP_VERSION,
    'framework' => InstalledVersions::getPrettyVersion('laravel/framework'),
    'livewire' => InstalledVersions::getPrettyVersion('livewire/livewire'),
    'livewireCommit' => InstalledVersions::getReference('livewire/livewire'),
    'composerLockSha256' => hash_file('sha256', base_path('composer.lock')),
    'clock' => getenv('OXWIRE_ORACLE_CASE') === 'uploads-s3' ? 'real' : OracleServiceProvider::CLOCK,
    'debug' => config('app.debug'),
]);
