<?php

// In-process Laravel and Livewire oracle. No browser or server is needed.
use Composer\InstalledVersions;
use Illuminate\Contracts\Console\Kernel;
use Illuminate\Support\Facades\Validator;
use Illuminate\Validation\Rules\Password;
use Illuminate\Validation\ValidationException;
use Livewire\Component;

$app = require __DIR__.'/bootstrap/app.php';
$app->make(Kernel::class)->bootstrap();

function input(bool $valid): array
{
    $item = [
        'name' => $valid ? 'valid' : 'abc',
        'password' => $valid ? 'Good123!' : 'abc',
        'extra' => true,
    ];

    return [
        'items' => ['a.b' => $item, 'plain' => $item],
        'account' => 'main',
    ];
}

// Laravel's DataAwareRule interface exposes its encoded nested keys. Decode
// only the known literal key for this comparison, since the spelling of the
// random Laravel placeholder isn't part of the rule-facing Oxwire contract.
function publicInput(array $data): array
{
    $items = $data['items'];
    $dotted = array_key_first($items);
    if ($dotted === 'a.b' || preg_match('/^a__dot__[a-zA-Z0-9]+b$/D', $dotted)) {
        $data['items'] = ['a.b' => $items[$dotted]] + $items;
        if ($dotted !== 'a.b') {
            unset($data['items'][$dotted]);
        }
    }

    return $data;
}

final class ObserveInput implements \Illuminate\Contracts\Validation\ValidationRule, \Illuminate\Contracts\Validation\DataAwareRule
{
    private array $data = [];

    public function __construct(private stdClass $trace, private bool $reject) {}

    public function setData(array $data): static
    {
        $this->data = publicInput($data);

        return $this;
    }

    public function validate(string $attribute, mixed $value, Closure $fail): void
    {
        $this->trace->rules[] = [$attribute, $value, $this->data];
        if ($this->reject) {
            $fail('Check :attribute.');
        }
    }
}

function rules(bool $valid, stdClass $trace): array
{
    return [
        'items' => ['array'],
        'items.*.name' => [
            new ObserveInput($trace, ! $valid),
            $valid ? 'min:4' : 'min:5',
            $valid ? 'max:6' : 'max:2',
        ],
        'account' => [new ObserveInput($trace, false)],
        'items.*.password' => [Password::min(8)->symbols()->numbers()],
    ];
}

function labels(): array
{
    return [
        'items.*.name' => 'item name',
        'items.*.password' => 'item password',
    ];
}

function messages(): array
{
    return [
        'items.a.b.name.max' => 'Shorten :attribute to :max characters.',
        'items.*.name.max' => 'Shorten :attribute to :max characters.',
    ];
}

function after($validator, stdClass $trace): void
{
    $validator->after(function ($validator) use ($trace) {
        $trace->after = [publicInput($validator->getData()), $validator->errors()->toArray()];
    });
}

final class LiteralValidationFixture extends Component
{
    public array $items;
    public string $account = 'main';

    public function runCase(bool $valid, stdClass $trace): array
    {
        $this->items = input($valid)['items'];
        $this->withValidator(fn ($validator) => after($validator, $trace));
        try {
            return $this->validate(rules($valid, $trace), messages(), labels());
        } catch (ValidationException $failure) {
            $this->setErrorBag($failure->validator->errors());

            return [];
        }
    }
}

$result = ['provenance' => [
    'laravel' => InstalledVersions::getPrettyVersion('laravel/framework'),
    'livewire' => InstalledVersions::getPrettyVersion('livewire/livewire'),
]];
foreach (['invalid' => false, 'valid' => true] as $case => $valid) {
    $trace = (object) ['rules' => []];
    $validator = Validator::make(input($valid), rules($valid, $trace), messages(), labels());
    after($validator, $trace);
    $validated = $validator->fails() ? [] : $validator->validated();
    $laravel = [
        'validated' => (object) $validated,
        'rules' => $trace->rules,
        'hook' => [$trace->after[0], (object) $trace->after[1]],
        'errors' => (object) $validator->errors()->toArray(),
    ];
    $trace = (object) ['rules' => []];
    $component = new LiteralValidationFixture;
    $livewire = [
        'validated' => (object) $component->runCase($valid, $trace),
        'rules' => $trace->rules,
        'hook' => [$trace->after[0], (object) $trace->after[1]],
        'errors' => (object) $component->getErrorBag()->toArray(),
    ];
    if ($laravel != $livewire) {
        throw new LogicException('Laravel and Livewire disagree for '.$case);
    }
    $result[$case] = $livewire;
}

echo json_encode($result, JSON_PRETTY_PRINT | JSON_THROW_ON_ERROR), "\n";
