<?php

// Native oracle for WP2 value codec bytes. Run from any working directory:
// php8.4 conformance/php/record-value-codecs.php > conformance/native/value-codecs.json
require __DIR__.'/vendor/autoload.php';

use Illuminate\Contracts\Console\Kernel;
use Livewire\Component;
use Livewire\Mechanisms\HandleComponents\ComponentContext;
use Livewire\Mechanisms\HandleComponents\HandleComponents;
use Livewire\Mechanisms\HandleComponents\Synthesizers\CarbonSynth;
use Livewire\Mechanisms\HandleSynths\HandleSynths;

$app = require __DIR__.'/bootstrap/app.php';
$app->make(Kernel::class)->bootstrap();
date_default_timezone_set('Europe/Brussels');
\Carbon\Carbon::setTestNow('2026-07-12T10:20:30+02:00');

enum ProbeStatus: string
{
    case Published = 'published';
}

enum ProbePriority: int
{
    case High = 2;
}

class CodecComponent extends Component
{
    public $rows;
    public $object;
    public string $plain = 'before';
    public ?int $optionalInt = 7;
    public int $required = 7;
    public ?float $optionalFloat = 7;
}

class CodecScalarQuiet extends Component
{
    public int $required = 7;

    public function render()
    {
        return '<div>constant</div>';
    }
}

class CodecScalarRead extends CodecScalarQuiet
{
    public function rendering()
    {
        $value = $this->required;
    }
}

$synths = new HandleSynths;
$component = new CodecComponent;
$component->setId('codec-probe');
$component->setName('codec-probe');
$context = new ComponentContext($component);
$encode = fn ($value, $path) => $synths->dehydrate($value, $context, $path);
$updates = app(HandleComponents::class);

$date = '2026-07-12T10:20:30.654321 Europe/Brussels';
$mount = [];
foreach ([
    'status' => ProbeStatus::Published,
    'priority' => ProbePriority::High,
    'native' => new DateTime($date),
    'nativeImmutable' => new DateTimeImmutable($date),
    'carbon' => new Carbon\Carbon($date),
    'carbonImmutable' => new Carbon\CarbonImmutable($date),
    'illuminate' => new Illuminate\Support\Carbon($date),
    'rows' => collect([['name' => 'A'], ['name' => 'B']]),
    'emptyCollection' => collect(),
    'text' => str('café/path 🐦'),
    'object' => (object) ['a' => [1, null], 'status' => str('published')],
    'emptyObject' => (object) [],
    'numericObject' => (object) ['0' => 'zero'],
    'array' => [1, null],
    'mixed' => [1 => 'one', '01' => 'leading', 0 => 'zero'],
    'emptyArray' => [],
    'integer' => 42,
    'fraction' => 3.25,
    'integralFloat' => 2.0,
    'exponent' => 1e-7,
    'negativeZero' => -0.0,
    'nullable' => null,
] as $path => $value) {
    $mount[$path] = $encode($value, $path);
}

$component->rows = collect([['name' => 'A'], ['name' => 'B']]);
$component->object = (object) ['member' => 'before'];
$edits = [];
foreach (['rows.0.name' => 'Z', 'rows.0' => '__rm__', 'rows.4.name' => 'E', 'plain' => '__rm__'] as $path => $value) {
    $root = explode('.', $path)[0];
    $updates->updateProperty($component, $path, $value, $context);
    $edits[] = ['path' => $path, 'value' => $value, 'result' => $encode($component->$root, $root)];
}
try {
    $updates->updateProperty($component, 'object.member', '__rm__', $context);
    throw new LogicException('stdClass unexpectedly implemented unset');
} catch (Exception $error) {
    if (! str_contains($error->getMessage(), "doesn't support unsetting")) {
        throw $error;
    }
}

$numbers = [];
foreach (['', null, '  +2e1 ', '2.5', 2.5, true, 'oops', '1e100', '9223372036854775808'] as $value) {
    $entry = ['value' => $value];
    foreach (['optionalInt', 'optionalFloat'] as $path) {
        try {
            $next = $synths->hydrateForUpdate([], $path, $value, $context);
            $updates->updateProperty($component, $path, $next, $context);
            $entry[$path] = ['value' => $component->$path];
        } catch (Symfony\Component\HttpKernel\Exception\HttpException $error) {
            $entry[$path] = ['status' => $error->getStatusCode()];
        }
    }
    $numbers[] = $entry;
}

$dates = [];
foreach (['2026-03-29T02:30', '2026-10-25T02:30', '2026-07-12', '2026-07-12T20:01:02Z', '2026-02-31', '1011-02-05T01:45', '2026-07-12T10:20:30.5+02:03:59', '2026-07-12T10:20:30-00:00:30', 'not a date'] as $value) {
    $entry = ['value' => $value];
    try {
        $entry['result'] = $encode(CarbonSynth::hydrateFromType(DateTime::class, $value), 'native');
    } catch (Throwable $e) {
        $entry['error'] = $e::class;
    }
    $dates[] = $entry;
}

$clears = [];
foreach ([CodecScalarQuiet::class, CodecScalarRead::class] as $type) {
    foreach ([null, ''] as $value) {
        try {
            $test = \Livewire\Livewire::test($type)->set('required', $value);
            $state = (new ReflectionProperty($test, 'lastState'))->getValue($test);
            $status = $state->getResponse()->getStatusCode();
        } catch (Throwable $e) {
            $status = app(Illuminate\Contracts\Debug\ExceptionHandler::class)->render(request(), $e)->getStatusCode();
        }
        $clears[] = ['reads' => $type === CodecScalarRead::class, 'value' => $value, 'status' => $status];
    }
}

$out = [
    'provenance' => [
        'php' => PHP_VERSION,
        'framework' => Composer\InstalledVersions::getPrettyVersion('laravel/framework'),
        'livewire' => Composer\InstalledVersions::getPrettyVersion('livewire/livewire'),
        'livewireCommit' => Composer\InstalledVersions::getReference('livewire/livewire'),
        'timezone' => date_default_timezone_get(),
        'clock' => '2026-07-12T10:20:30+02:00',
    ],
    'mountJson' => json_encode($mount, JSON_THROW_ON_ERROR),
    'edits' => $edits,
    'numbers' => $numbers,
    'dates' => $dates,
    'clears' => $clears,
];
echo json_encode($out, JSON_PRETTY_PRINT | JSON_THROW_ON_ERROR).PHP_EOL;
