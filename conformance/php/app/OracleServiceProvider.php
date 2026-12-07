<?php

namespace OxwireOracle;

use Illuminate\Support\Facades\Date;
use Illuminate\Support\ServiceProvider;
use Illuminate\Support\Str;
use Livewire\Livewire;

/** Boot the deterministic, development-only reference app. */
final class OracleServiceProvider extends ServiceProvider
{
    public const CLOCK = '2026-12-04T10:00:00+00:00';

    public function register(): void
    {
        if (getenv('OXWIRE_ORACLE_CASE') === 'pagination') {
            config(['livewire.pagination_theme' => 'bootstrap']);
        }
        if (getenv('OXWIRE_ORACLE_CASE') === 'legacy') {
            config(['livewire.legacy_model_binding' => true]);
        }
    }

    public function boot(): void
    {
        if (getenv('OXWIRE_ORACLE_CASE') !== 'uploads-s3') {
            Date::setTestNow(self::CLOCK);
        }

        $sequence = 0;
        Str::createRandomStringsUsing(static function (int $length) use (&$sequence): string {
            // Livewire uses Str::random(20) for component IDs. Let Laravel
            // still generate genuine session IDs and CSRF tokens.
            if ($length !== 20) {
                return substr(bin2hex(random_bytes((int) ceil($length / 2))), 0, $length);
            }

            $mount = request()->query('reload', '');
            $suffix = is_string($mount) && $mount !== '' ? '-'.$mount : '';

            // The late module mounts on an update request, which starts a
            // fresh sequence. Keep its ID distinct from the original root.
            if (getenv('OXWIRE_ORACLE_CASE') === 'modules' && request()->hasHeader('X-Livewire')) {
                $suffix .= '-update';
            }

            return substr(hash('sha256', 'component-'.++$sequence.$suffix), 0, $length);
        });

        \Illuminate\Support\Facades\Gate::define('fixture-permitted', static fn ($user = null) => true);
        \Illuminate\Support\Facades\Gate::define('fixture-denied', static fn ($user = null) => \Illuminate\Auth\Access\Response::deny('JSON fixture denial'));
        \Illuminate\Support\Facades\Gate::define('fixture-denied-action', static fn ($user = null) => false);
        \Illuminate\Support\Facades\Gate::define('fixture-first-policy', static function ($user = null, int $id = 0) {
            session()->put('fixture.authorized-id', $id);

            return $id === 7;
        });
        \Illuminate\Support\Facades\Gate::define('fixture-second-policy', static fn ($user = null, int $id = 0) =>
            session()->get('fixture.authorized-id') === $id);
        if (getenv('OXWIRE_ORACLE_CASE') === 'lifecycle') {
            \Livewire\on('request', static function ($components) {
                return static function ($payload) {
                    foreach ($payload as &$component) {
                        foreach ($component['calls'] as &$call) {
                            if ($call['method'] === 'gated' && $call['params'] === [6]) {
                                $call['params'] = [7];
                            }
                        }
                    }

                    return $payload;
                };
            });
            \Livewire\on('response', static fn () =>
                static fn ($payload) => [...$payload, 'fixtureHook' => true]);
        }
        Livewire::component('action-effects', ActionEffects::class);
        Livewire::addNamespace('fixture', resource_path('views/modules'));
        Livewire::component('uploads', Uploads::class);
        Livewire::component('streaming', Streaming::class);
        if (getenv('OXWIRE_ORACLE_CASE') === 'uploads-s3') {
            config([
                'livewire.temporary_file_upload.disk' => 'fixture-s3',
                'filesystems.disks.fixture-s3' => [
                    'driver' => 's3',
                    'endpoint' => getenv('OXWIRE_FIXTURE_S3_ENDPOINT'),
                    'bucket' => getenv('OXWIRE_FIXTURE_S3_BUCKET'),
                    'region' => 'us-east-1',
                    'key' => getenv('OXWIRE_FIXTURE_S3_KEY'),
                    'secret' => getenv('OXWIRE_FIXTURE_S3_SECRET'),
                    'use_path_style_endpoint' => true,
                ],
            ]);
        }
        if (getenv('OXWIRE_ORACLE_CASE') === 'uploads') {
            config([
                'livewire.temporary_file_upload.rules' => 'required|file|image|max:1',
                'livewire.temporary_file_upload.directory' => 'fixture-tmp',
                'livewire.temporary_file_upload.max_upload_time' => 3,
                'livewire.temporary_file_upload.preview_mimes' => ['png'],
                'livewire.temporary_file_upload.middleware' => UploadMiddleware::class,
                'livewire.temporary_file_upload.disk' => 'fixture-local',
                'filesystems.disks.fixture-local' => [
                    'driver' => 'local',
                    'root' => getenv('OXWIRE_ORACLE_SESSION_DIR').'/uploads',
                ],
            ]);
        }
        Livewire::component('events', Events::class);
        Livewire::component('blade-effects', BladeEffects::class);
        Livewire::component('island-effects', IslandEffects::class);
        Livewire::component('page-effects', PageEffects::class);
        if (getenv('OXWIRE_ORACLE_CASE') === 'page-effects') {
            config([
                'livewire.inject_assets' => false,
                'livewire.navigate.show_progress_bar' => false,
            ]);
            Livewire::useScriptTagAttributes(['data-fixture-script' => 'fixture']);
        }
        Livewire::component('layout-stack', LayoutStack::class);
        Livewire::component('islands-inline', IslandsInline::class);
        Livewire::component('nesting', Nesting::class);
        Livewire::component('nesting-child', NestingChild::class);
        Livewire::component('lazy-value', LazyValue::class);
        Livewire::component('model-panel', ModelPanel::class);
        Livewire::component('pagination-panel', PaginationPanel::class);
        Livewire::component('pagination-local', PaginationLocal::class);
        Livewire::component('legacy-panel', LegacyPanel::class);
        Livewire::component('request-followups', RequestFollowups::class);
        if (in_array(getenv('OXWIRE_ORACLE_CASE'), ['model', 'legacy', 'pagination', 'pagination-local', 'request-followups'], true)) {
            ModelRow::seed();
        }
        Livewire::component('reactivity', Reactivity::class);
        Livewire::component('reactivity-child', ReactivityChild::class);
        Livewire::component('slots', Slots::class);
        Livewire::component('slot-panel', SlotPanel::class);
        Livewire::component('modelable', Modelable::class);
        Livewire::component('modelable-input', ModelableInput::class);
        Livewire::component('event-receiver', EventReceiver::class);
        Livewire::component('page-context', PageContext::class);
        Livewire::component('counter', Counter::class);
        Livewire::component('cart', Cart::class);
        Livewire::component('checkout', Checkout::class);
        Livewire::component('lifecycle', Lifecycle::class);
        Livewire::component('preferences', Preferences::class);
    }
}
