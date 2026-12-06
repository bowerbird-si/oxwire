<?php

// php8.5 conformance/php/record-domain-codecs.php > conformance/native/domain-codecs.json
require __DIR__.'/vendor/autoload.php';

use Illuminate\Contracts\Console\Kernel;
use Illuminate\Database\Eloquent\Collection;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\ModelNotFoundException;
use Illuminate\Database\Eloquent\Relations\Relation;
use Livewire\Component;
use Livewire\Form;
use Livewire\Mechanisms\HandleComponents\ComponentContext;
use Livewire\Mechanisms\HandleSynths\HandleSynths;
use Livewire\Wireable;

$app = require __DIR__.'/bootstrap/app.php';
$app->make(Kernel::class)->bootstrap();

class ProbeWireable implements Wireable
{
    public function toLivewire()
    {
        return ['name' => 'Jane', 'flags' => [true]];
    }

    public static function fromLivewire($value)
    {
        return new self;
    }
}

class ProbeForm extends Form
{
    public string $title = 'Hello';
    public array $tags = ['rust'];
}

class ProbePost extends Model
{
    public function owner()
    {
        throw new LogicException('fixture relation must already be loaded');
    }

    public function newQueryForRestoration($ids)
    {
        return new class
        {
            public function useWritePdo()
            {
                return $this;
            }

            public function firstOrFail()
            {
                throw new ModelNotFoundException;
            }
        };
    }
}

class ProbeDomain extends Component
{
    public array $trace = [];
    public ProbeForm $form;

    protected function rules()
    {
        return ['legacy.title' => 'string', 'legacyMany.*.title' => 'string', 'legacyRelation.owner.title' => 'string'];
    }

    public function updating($name)
    {
        $this->trace[] = 'updating:'.$name;
    }

    public function updated($name)
    {
        $this->trace[] = 'updated:'.$name;
    }

    public function render()
    {
        return '<div>{{ $form->title }}</div>';
    }
}

$contextComponent = new ProbeDomain;
$contextComponent->setId('domain-probe');
$context = new ComponentContext($contextComponent);
$modern = new HandleSynths;
$modern->registerSynth([
    Livewire\Features\SupportFormObjects\FormObjectSynth::class,
    Livewire\Features\SupportWireables\WireableSynth::class,
    Livewire\Features\SupportModels\ModelSynth::class,
    Livewire\Features\SupportModels\EloquentCollectionSynth::class,
]);
$legacy = new HandleSynths;
$legacy->registerSynth([
    Livewire\Features\SupportLegacyModels\EloquentModelSynth::class,
    Livewire\Features\SupportLegacyModels\EloquentCollectionSynth::class,
]);

$row = new ProbePost;
$row->setRawAttributes(['id' => 12, 'title' => 'Hello']);
$row->exists = true;
$second = clone $row;
$second->setRawAttributes(['id' => 3, 'title' => 'Bye']);
$rows = new Collection([$row, $second, $row]);
$withOwner = clone $row;
$withOwner->setRelation('owner', $second);
Relation::morphMap(['probe-post' => ProbePost::class]);

$mount = [];
foreach ([
    'wireable' => new ProbeWireable,
    'form' => new ProbeForm($contextComponent, 'form'),
    'model' => $row,
    'unsaved' => new ProbePost,
    'models' => $rows,
    'emptyModels' => new Collection,
] as $path => $value) {
    $mount[$path] = $modern->dehydrate($value, $context, $path);
}
foreach ([
    'legacy' => $row,
    'legacyMany' => $rows,
    'legacyPrivate' => $row,
    'legacyRelation' => $withOwner,
] as $path => $value) {
    $mount[$path] = $legacy->dehydrate($value, $context, $path);
}

$component = \Livewire\Livewire::test(ProbeDomain::class)->set('form', ['title' => 'Updated', 'tags' => ['go']]);
$trace = $component->get('trace');

$synth = new \Livewire\Features\SupportModels\ModelSynth($context, 'model');
$restored = $synth->hydrate(null, ['class' => 'probe-post', 'key' => 404, 's' => 'mdl']);
$missing = ['deferred' => (new ReflectionClass($restored))->isUninitializedLazyObject($restored)];
try {
    $restored->getKey();
} catch (ModelNotFoundException $e) {
    $missing['error'] = $e::class;
}

class ProbeLockedForm extends Form
{
    #[\Livewire\Attributes\Locked]
    public string $owner = 'owner';
    public string $title = 'before';
}

class ProbeLockedDomain extends Component
{
    public ProbeLockedForm $form;

    public function render()
    {
        return '<div>{{ $form->title }}</div>';
    }
}

$protectedEdits = [];
foreach (['unchangedLockedEcho' => ['owner' => 'owner'], 'literalRemovalMarker' => ['title' => '__rm__']] as $case => $value) {
    try {
        \Livewire\Livewire::test(ProbeLockedDomain::class)->set('form', $value);
        $protectedEdits[$case] = 'accepted';
    } catch (Throwable $e) {
        $protectedEdits[$case] = $e::class;
    }
}

class ProbeSequentialDomain extends Component
{
    public array $rows = [['id' => 1, 'title' => 'one'], ['id' => 2, 'title' => 'two']];
    public array $row_map = ['slot' => ['id' => 1, 'title' => 'one']];
    public ?array $optional = null;
    public array $plain = [['id' => 1, 'title' => 'one'], ['id' => 2, 'title' => 'two']];
    public string $mode = '';
    public array $finished = [];

    public function updating($path)
    {
        if ($path === 'rows') { array_shift($this->rows); }
        if ($path === 'row_map.slot.title') { $this->row_map['slot'] = ['id' => 9, 'title' => 'swapped']; }
        if ($path === 'mode' && $this->mode === 'duplicate') { $this->rows[1]['id'] = $this->rows[0]['id']; }
        if ($path === 'mode' && $this->mode === 'move') { $this->rows = array_reverse($this->rows); }
    }

    public function updated($path) { $this->finished[] = $path; }
    public function mount($mode = '') { $this->mode = $mode; }
    public function render() { return '<div>sequential</div>'; }
}

$sequential = [];
foreach ([
    'recreate' => ['', ['rows' => [['id' => 1, 'title' => 'recreated'], ['id' => 2, 'title' => 'two']]], 'rows'],
    'map' => ['', ['row_map.slot.title' => 'written'], 'row_map'],
    'duplicate' => ['duplicate', ['mode' => '', 'rows.1.title' => 'written'], 'rows'],
    'moved' => ['move', ['mode' => '', 'rows.0.title' => 'zero', 'rows.1.title' => 'one'], 'rows'],
    'optional' => ['', ['optional' => ['id' => 7, 'title' => 'new']], 'optional'],
    'deletion' => ['', ['plain.0' => '__rm__'], 'plain'],
] as $case => [$mode, $updates, $field]) {
    $observed = \Livewire\Livewire::test(ProbeSequentialDomain::class, ['mode' => $mode])->update([], $updates);
    $sequential[$case] = [$observed->get($field), $observed->get('finished')];
}

class ProbeRequiredPair implements Wireable
{
    public function __construct(public string $first, public string $second) {}

    public function toLivewire() { return ['first' => $this->first, 'second' => $this->second]; }

    public static function fromLivewire($value)
    {
        if (! isset($value['first'], $value['second'])) {
            throw new InvalidArgumentException('Incomplete pair');
        }
        return new self($value['first'], $value['second']);
    }
}

class ProbeNumericForm extends Form
{
    public int $count = 0;
}

class ProbeNumericWireable implements Wireable
{
    public int $count = 0;
    public $untyped = 0;
    public array $numbers = [0];

    public function toLivewire() { return get_object_vars($this); }

    public static function fromLivewire($value)
    {
        $instance = new self;
        foreach ($value as $key => $child) {
            $instance->$key = $child;
        }

        return $instance;
    }
}

enum ProbeHookPriority: int
{
    case Low = 1;
    case High = 2;
}

enum ProbeHookLabel: string
{
    case Zero = '0';
    case One = '1';
    case Fraction = '1.5';
    case Large = '1.2345678901235E+20';
}

class ProbeUpdateArguments extends Component
{
    public static array $trace = [];
    public int $count = 0;
    public float $weight = 0;
    public ?int $optionalCount = 0;
    public ?float $optionalWeight = 0;
    public array $numbers = [0];
    public array $wrapper = ['nested' => null, 'count' => 0];
    public array $parents = [
        ['id' => 10, 'children' => [['id' => 1, 'title' => 'one']]],
        ['id' => 20, 'children' => [['id' => 2, 'title' => 'two']]],
    ];
    public array $rows = [['id' => 1, 'count' => 0], ['id' => 2]];
    public ProbeNumericForm $form;
    public ProbeNumericWireable $typed;
    public array $priorities = [ProbeHookPriority::Low, null];
    public ?ProbeHookPriority $priority = null;
    public array $labels = [ProbeHookLabel::Zero];
    public bool $clearPriority = false;
    public array $entries = ['target' => ['title' => 'before']];
    public ProbeRequiredPair $pair;

    public function mount()
    {
        $this->pair = new ProbeRequiredPair('first', 'second');
        $this->typed = new ProbeNumericWireable;
    }

    public function boot() { self::$trace[] = ['boot']; }

    public function updating($path, $value)
    {
        self::$trace[] = ['updating', $path, get_debug_type($value), $value];
        if ($path === 'rows') { $this->rows[] = ['id' => 3]; }
        if ($path === 'parents.0.children') { $this->parents = array_reverse($this->parents); }
        if ($path === 'clearPriority') { $this->priorities[0] = null; }
        if ($path === 'entries.target.title') { $this->entries['target'] = 'no longer an array'; }
    }

    public function updated($path, $value) { self::$trace[] = ['updated', $path, get_debug_type($value), $value]; }

    public function render() { return '<div>update arguments</div>'; }
}

$updateArguments = [];
foreach ([
    'integer' => [['count' => '42'], 'count'],
    'roundedInteger' => [['count' => '1.00000000000000001'], 'count'],
    'exponentInteger' => [['count' => " \t+.5e1\r"], 'count'],
    'underflowInteger' => [['count' => '-1e-9999'], 'count'],
    'overflowIntegerText' => [['count' => '9223372036854775808'], 'count'],
    'wideUnsignedIntegerExponent' => [['count' => '18446744073709551615e0'], 'count'],
    'wideUnsignedIntegerText' => [['count' => '18446744073709551615'], 'count'],
    'numericPrefixInteger' => [['count' => '42x'], 'count'],
    'clearInteger' => [['optionalCount' => ''], 'optionalCount'],
    'floatProperty' => [['weight' => 42], 'weight'],
    'floatText' => [['weight' => " \t-1.25e1\r"], 'weight'],
    'negativeZeroFloat' => [['weight' => '-0'], 'weight'],
    'underflowFloat' => [['weight' => '-1e-9999'], 'weight'],
    'numericPrefixFloat' => [['weight' => '42x'], 'weight'],
    'namedFloat' => [['weight' => 'INF'], 'weight'],
    'clearFloat' => [['optionalWeight' => ''], 'optionalWeight'],
    'arrayElement' => [['numbers.0' => '42'], 'numbers'],
    'arrayField' => [['wrapper.count' => '42'], 'wrapper.count'],
    'arrayRowField' => [['rows.0.count' => '42'], 'rows.0.count'],
    'formField' => [['form.count' => '42'], 'form.count'],
    'wireableField' => [['typed.count' => '42'], 'typed.count'],
    'wireableUntypedField' => [['typed.untyped' => '42'], 'typed.untyped'],
    'wireableArraySlot' => [['typed.numbers.0' => '42'], 'typed.numbers'],
    'existingEnumSlot' => [['priorities.0' => '2'], 'priorities'],
    'enumFromSnapshot' => [['clearPriority' => true, 'priorities.0' => '2'], 'priorities'],
    'clearEnumSlot' => [['priorities.0' => ''], 'priorities'],
    'nullEnumSlot' => [['priorities.1' => '2'], 'priorities'],
    'enumArray' => [['priorities' => ['2', '1']], 'priorities'],
    'stringEnumFloat' => [['labels.0' => 1.5], 'labels'],
    'stringEnumFalse' => [['labels.0' => false], 'labels'],
    'stringEnumText' => [['labels.0' => '1.5'], 'labels'],
    'stringEnumLargeFloat' => [['labels.0' => 1.234567890123456e20], 'labels'],
    'declaredEnum' => [['priority' => '2'], 'priority'],
    'nestedOptionalCreation' => [['wrapper' => ['nested' => ['id' => 7, 'title' => 'new']]], 'wrapper'],
    'mixedReorder' => [['rows' => [['id' => 2, 'title' => 'written'], ['id' => 1]]], 'rows'],
    'ownerSwap' => [['parents.0.children' => [['id' => 1, 'title' => 'written']]], 'parents'],
    'fraction' => [['count' => '4.5'], 'count'],
    'reorderWithHookAppend' => [['rows' => [['id' => 2], ['id' => 1]]], 'rows'],
    'incompletePair' => [['count' => '5', 'pair' => ['first' => 'written']], 'pair'],
    'unwritableAfterHook' => [['entries.target.title' => 'written'], 'entries'],
] as $case => [$updates, $field]) {
    $observed = \Livewire\Livewire::test(ProbeUpdateArguments::class);
    ProbeUpdateArguments::$trace = [];
    try {
        $observed->update([], $updates);
        if (in_array($case, ['wideUnsignedIntegerText', 'wideUnsignedIntegerExponent'], true)) {
            $status = \Livewire\invade($observed)->lastState->getResponse()->getStatusCode();
            $result = ['status' => $status];
        } else {
            $result = ['value' => data_get($observed->instance(), $field)];
        }
    } catch (Throwable $e) {
        $result = ['error' => $e::class];
    }
    $updateArguments[$case] = $result + ['trace' => ProbeUpdateArguments::$trace];
}

$out = [
    'provenance' => [
        'php' => PHP_VERSION,
        'framework' => Composer\InstalledVersions::getPrettyVersion('laravel/framework'),
        'livewire' => Composer\InstalledVersions::getPrettyVersion('livewire/livewire'),
        'livewireCommit' => Composer\InstalledVersions::getReference('livewire/livewire'),
    ],
    'mountJson' => json_encode($mount, JSON_THROW_ON_ERROR),
    'trace' => $trace,
    'missing' => $missing,
    'protectedEdits' => $protectedEdits,
    'sequential' => $sequential,
    'updateArguments' => $updateArguments,
];
echo json_encode($out, JSON_PRETTY_PRINT | JSON_PRESERVE_ZERO_FRACTION | JSON_THROW_ON_ERROR).PHP_EOL;
