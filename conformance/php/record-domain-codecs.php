<?php

// php8.4 conformance/php/record-domain-codecs.php > conformance/native/domain-codecs.json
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
];
echo json_encode($out, JSON_PRETTY_PRINT | JSON_THROW_ON_ERROR).PHP_EOL;
