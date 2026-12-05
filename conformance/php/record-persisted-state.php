<?php

// php8.4 conformance/php/record-persisted-state.php > conformance/native/persisted-state.json
require __DIR__.'/vendor/autoload.php';

use Illuminate\Contracts\Console\Kernel;
use Illuminate\Support\Carbon;
use Illuminate\Support\Facades\Session as Store;
use Livewire\Attributes\Session;
use Livewire\Attributes\Url;
use Livewire\Component;
use Livewire\Features\SupportAttributes\AttributeLevel;
use Livewire\Features\SupportComputed\BaseComputed;
use Livewire\Features\SupportQueryString\BaseUrl;

$app = require __DIR__.'/bootstrap/app.php';
$app->make(Kernel::class)->bootstrap();
$clock = Carbon::parse('2026-07-12T10:20:30Z');
Carbon::setTestNow($clock);

class PersistedProbe extends Component
{
    public static array $calls = [];
    public string $keep = 'base';
    public array $nested = ['fixed' => 'original'];
    public array $account = ['id' => 12];

    public function probe()
    {
        return self::$calls['computed'] = (self::$calls['computed'] ?? 0) + 1;
    }

    public function nullable()
    {
        self::$calls['null'] = (self::$calls['null'] ?? 0) + 1;
        return null;
    }

    public function getOldValueProperty()
    {
        return self::$calls['legacy'] = (self::$calls['legacy'] ?? 0) + 1;
    }
}

function computed(Component $component, string $method = 'probe', array $options = []): BaseComputed
{
    $attribute = new BaseComputed(...$options);
    $attribute->__boot($component, AttributeLevel::METHOD, $method);
    return $attribute;
}

function readValue(BaseComputed $attribute): mixed
{
    $value = null;
    $attribute->handleMagicGet(function ($next) use (&$value) { $value = $next; });
    return $value;
}

function instance(string $id): PersistedProbe
{
    $value = new PersistedProbe;
    $value->setId($id);
    $value->setName('persisted-probe');
    return $value;
}

$first = instance('one');
$second = instance('two');
$persist = computed($first, options: ['persist' => true, 'seconds' => 2]);
$cache = computed($first, options: ['cache' => true, 'key' => 'domain-total', 'seconds' => 2]);
$null = computed($first, 'nullable');
$observed = [
    'persist' => readValue($persist),
    'persistRepeat' => readValue($persist),
    'persistSameId' => readValue(computed(instance('one'), options: ['persist' => true, 'seconds' => 2])),
    'persistOtherId' => readValue(computed($second, options: ['persist' => true, 'seconds' => 2])),
    'cache' => readValue($cache),
    'cacheOtherId' => readValue(computed($second, options: ['cache' => true, 'key' => 'domain-total', 'seconds' => 2])),
];
$cache->handleMagicUnset();
$observed['cacheForgotten'] = readValue($cache);
Carbon::setTestNow($clock->copy()->addSeconds(3));
$observed['cacheExpired'] = readValue(computed($second, options: ['cache' => true, 'key' => 'domain-total', 'seconds' => 2]));
readValue($null);
readValue($null);
$observed['nullCalls'] = PersistedProbe::$calls['null'];
$observed['legacy'] = $first->oldValue;
$observed['legacyRepeat'] = $first->oldValue;
unset($first->oldValue);
$observed['legacyForgotten'] = $first->oldValue;

class SessionThenUrl extends Component
{
    #[Session(key: 'oracle-first')]
    #[Url(as: 'q')]
    public string $value = 'default';

    public function render()
    {
        return '<div>{{ $value }}</div>';
    }
}

class UrlThenSession extends Component
{
    #[Url(as: 'q')]
    #[Session(key: 'oracle-second')]
    public string $value = 'default';

    public function render()
    {
        return '<div>{{ $value }}</div>';
    }
}

class LegacyUrl extends Component
{
    #[Session(key: 'oracle-third')]
    public string $value = 'default';
    protected $queryString = ['value' => ['as' => 'q', 'keep' => true, 'except' => 'all']];

    public function render()
    {
        return '<div>{{ $value }}</div>';
    }
}

class JsonUrl extends Component
{
    #[Url(as: 'q')]
    public array $value = [];

    public function render()
    {
        return '<div>query</div>';
    }
}

$binding = [];
foreach ([
    'oracle-first' => SessionThenUrl::class,
    'oracle-second' => UrlThenSession::class,
    'oracle-third' => LegacyUrl::class,
] as $key => $type) {
    Store::put($key, 'session');
    $mounted = \Livewire\Livewire::withQueryParams(['q' => 'query'])->test($type);
    $binding[$key] = [
        'value' => $mounted->get('value'),
        'effect' => $mounted->effects['url']['value'],
    ];
}

$referer = new BaseUrl;
$queries = [];
foreach (['?q', '?q[2]=rust&q[]=go&q[tag]=php', '?q=first&q=last'] as $query) {
    $queries[$query] = $referer->getFromRefererUrlQueryString('https://example.test/'.$query, 'q', 'absent');
}
$duplicateJson = '{"a":"first","a":"last"}';
$queries['duplicateJson'] = [
    'input' => $duplicateJson,
    'value' => \Livewire\Livewire::withQueryParams(['q' => $duplicateJson])->test(JsonUrl::class)->get('value'),
];

$props = instance('properties');
$props->fill(['nested.extra' => 'added', 'keep' => 'new', 'nonPublic' => 'ignore']);
$properties = [
    'all' => $props->all(),
    'only' => $props->only(['nested.extra', 'missing']),
    'except' => $props->except(['nested']),
    'pullOne' => $props->pull('nested.extra'),
    'afterPull' => $props->all(),
];
$props->fill(['nested.fixed' => 'changed']);
$properties['pull'] = $props->pull(['nested.fixed']);
$props->resetExcept('keep');
$properties['afterResetExcept'] = $props->all();
$props->reset();
$properties['afterReset'] = $props->all();

$dynamic = \Livewire\Features\SupportSession\BaseSession::replaceDynamicPlaceholders('sort.{account.id}', $first);
$out = [
    'provenance' => [
        'php' => PHP_VERSION,
        'framework' => Composer\InstalledVersions::getPrettyVersion('laravel/framework'),
        'livewire' => Composer\InstalledVersions::getPrettyVersion('livewire/livewire'),
        'livewireCommit' => Composer\InstalledVersions::getReference('livewire/livewire'),
        'clock' => $clock->format(DATE_ATOM),
    ],
    'computed' => $observed,
    'binding' => $binding,
    'query' => $queries,
    'sessionKeys' => ['default' => 'lw'.crc32('persisted-probe'.'keep'), 'dynamic' => $dynamic],
    'properties' => $properties,
];
echo json_encode($out, JSON_PRETTY_PRINT | JSON_THROW_ON_ERROR).PHP_EOL;
