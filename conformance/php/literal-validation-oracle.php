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

// Validator-aware custom rules read through the very same root lookup as
// dependent rules. A missing NUL key must stay missing.
final class ObserveLookups implements \Illuminate\Contracts\Validation\ValidationRule, \Illuminate\Contracts\Validation\ValidatorAwareRule
{
    private \Illuminate\Validation\Validator $validator;

    public function __construct(private stdClass $trace) {}

    public function setValidator(\Illuminate\Validation\Validator $validator): static
    {
        $this->validator = $validator;

        return $this;
    }

    public function validate(string $attribute, mixed $value, Closure $fail): void
    {
        $this->trace->lookups[] = [
            $attribute,
            $value,
            $this->validator->getValue('account'),
            $this->validator->getValue('items.a.b.flag'),
            $this->validator->getValue("\0"),
        ];
    }
}

$data = [
    'account' => 'main',
    'confirm' => 'wrong',
    'items' => [
        'a.b' => ['name' => 'abc', 'flag' => 'go'],
        'a' => ['b' => ['name' => 'z', 'flag' => 'nested']],
    ],
    'groups' => [
        'north.east.zone' => ['items' => ['a.b.c' => ['flag' => 'go'], 'plain' => ['flag' => 'go']]],
        'plain' => ['items' => ['x.y' => ['flag' => 'go']]],
    ],
];
$trace = (object) ['lookups' => []];
$rules = [
    'account' => ['required'],
    'items.*.name' => ['min:4', new ObserveLookups($trace)],
    'items.a.b.name' => ['max:0', 'required_with:items.a\.b.flag'],
    'items.a.b.literal_required' => ['required_if:items.a\.b.flag,go'],
    'items.a\.b.nested_required' => ['required_with:items.a.b.flag'],
    'confirm' => ['same:account'],
    'groups.*.items.*.name' => ['required_if:account,main'],
    'groups.*.items.*.details' => ['required_with:groups.*.items.*.flag'],
    'groups.*.items.*.flag' => [new ObserveLookups($trace)],
];
$messages = [
    'items.a.b.literal_required.required_if' => ':attribute depends on :other.',
    'items.a.b.nested_required.required_with' => ':attribute depends on :values.',
    'confirm.same' => ':attribute must match :other.',
    'required_if' => ':attribute is required when :other is :value.',
    'required_with' => ':attribute is required with :values.',
];
$attributes = [
    'account' => 'Account code',
    'items.a.b.flag' => 'Item flag',
    'items.a.b.name' => 'Item name',
    'items.a.b.literal_required' => 'Nested name',
    'items.a.b.nested_required' => 'Literal name',
    'groups.north.east.zone.items.a.b.c.name' => 'Dotted name',
    'groups.*.items.*.name' => 'Group item name',
];
$validator = Validator::make($data, $rules, $messages, $attributes);
$validator->fails();
$result['dependencies'] = [
    'lookups' => $trace->lookups,
    // Preserve key order in the fixture, independent of JSON object comparison.
    'errors' => array_map(null, array_keys($validator->errors()->toArray()), array_values($validator->errors()->toArray())),
];

$explicit = ['items.plain' => ['max:2']];
$wildcard = ['items.*' => ['min:4']];
foreach (['wildcard_first' => $wildcard + $explicit, 'explicit_first' => $explicit + $wildcard] as $case => $rules) {
    $validator = Validator::make(['items' => ['plain' => 'abc', 'a.b' => 'abc']], $rules, [
        'items.*.min' => 'First wildcard message for :attribute.',
        'items.plain.min' => 'Later message for :attribute.',
        'items.a.b.min' => 'Literal message for :attribute.',
    ], [
        'items.*' => 'Wildcard label',
        'items.plain' => 'Exact label',
    ]);
    $validator->fails();
    $result['same_encoded_path'][$case] = $validator->errors()->toArray();
}

$many = [];
for ($i = 0; $i < 512; $i++) {
    $many['group.'.$i] = ['item.'.$i.'.leaf' => ['name' => 'valid', 'extra' => true]];
}
$validator = Validator::make(['groups' => $many], [
    'groups' => ['array'],
    'groups.*.*.name' => ['min:4'],
]);
$projected = $validator->validate()['groups'];
$result['many'] = [count($projected), $projected['group.0'], $projected['group.511']];

function recordValidation(array $data, array $rules, array $messages = [], array $attributes = []): array
{
    $validator = Validator::make($data, $rules, $messages, $attributes);
    $validated = $validator->fails() ? [] : $validator->validated();

    return ['errors' => (object) $validator->errors()->toArray(), 'validated' => (object) $validated];
}

$items = [
    'a.b.c' => ['flag' => 'go'],
    'a' => ['b' => ['c' => ['flag' => 'stop']]],
    'blue' => [],
    'red' => [],
];
$result['round7']['attributed'] = recordValidation(['items' => $items, 'mode' => 'blue'], [
    'items.*.name' => ['required_if:items.*.flag,go'],
    'items.a\.b\.c.escaped' => ['required_with:items.a\.b\.c.flag'],
    'items.*.wild' => ['required_if:mode,*'],
], [
    'items.a.b.c.escaped.required_with' => 'The escaped label is required.',
]);

final class EscapedSelectorFixture extends Component
{
    public array $items;
}

$only = 'items.a\.b\.c.needed';
$selectorResults = [];
foreach (['invalid' => [], 'valid' => ['needed' => 'ok']] as $case => $value) {
    foreach ([$only, 'items.*.needed'] as $declaration) {
        $fixture = new EscapedSelectorFixture;
        $fixture->items = ['a.b.c' => $value + ['extra' => true], 'a' => ['b' => ['c' => ['needed' => 'decoy']]]];
        $errors = [];
        try {
            $validated = $fixture->validateOnly($only, [$declaration => ['required']]);
        } catch (ValidationException $failure) {
            $validated = [];
            $errors = $failure->validator->errors()->toArray();
        }
        $selectorResults[$declaration][$case] = ['errors' => (object) $errors, 'validated' => (object) $validated];
    }
}
$result['round7']['only'] = $selectorResults[$only];

$result['round7']['implicit'] = recordValidation(['empty' => [], 'unrelated.key' => 'x'], [
    'empty' => ['filled', 'min:2'],
]);
$result['round7']['implicit_password'] = recordValidation(['empty' => [], 'unrelated.key' => 'x'], [
    'empty' => ['required', Password::min(8)],
]);
$result['round7']['password'] = recordValidation(['items' => ['a.b.c' => ['pass' => 'abc']]], [
    'items.*.pass' => [Password::min(8)->symbols()->numbers()],
]);
$trace = (object) ['rules' => []];
$result['round7']['custom'] = recordValidation(input(true), [
    'items.*.name' => [new ObserveInput($trace, false)],
]);
$result['round7']['custom']['trace'] = $trace->rules;

$group = ['group' => ['camelCase.x' => 'x']];
$result['round7']['default_label'] = recordValidation($group, ['group.*' => ['min:2']]);
$result['round7']['partial_wildcard'] = recordValidation(
    $group,
    ['group.*' => ['min:2']],
    ['group.camel*.x.min' => 'Please lengthen :attribute.'],
    ['group.camel*.x' => 'Display name'],
);
$result['round7']['value'] = recordValidation(
    ['items' => $items],
    ['items.*.name' => ['required_if:items.*.flag,go']],
    ['required_if' => ':attribute depends on :other being :value.'],
);

$dates = ['items' => ['blue' => ['a' => '2025-01-02', 'b' => '2025-01-02']]];
// A byte-truncated key does not abort validation or compare equal to a
// replacement character. A complete multibyte prefix still compares normally.
foreach ([
    'byte_precision' => [['東京' => [], 'blue' => []], 'bl', 'required_if'],
    'replacement_is_not_a_match' => [['東京' => [], '大阪' => []], '�', 'required_if'],
    'whole_character' => [['東京' => [], 'éclair' => [], 'blue' => []], 'é', 'required_if'],
    'byte_precision_unless' => [['東京' => [], 'blue' => []], 'bl', 'required_unless'],
] as $case => [$items, $mode, $rule]) {
    $result['round11'][$case] = recordValidation(
        ['items' => $items, 'mode' => $mode],
        ['items.*.name' => [$rule.':mode,%1$.2s']],
        [$rule => 'A name is required.'],
    );
}

foreach ([
    'required_stops' => [[], ['required']],
    'bail_stops' => [['name' => 'ok'], ['max:1', 'bail']],
    'conditional_stops' => [[], ['required_if:mode,*']],
    'required_passes' => [['name' => 'ok'], ['required']],
    'ordinary_failure_does_not_stop' => [['name' => 'ok'], ['max:1']],
    'missing_ordinary_rule_still_formats' => [[], ['same:sale%']],
] as $case => [$row, $rules]) {
    if ($case !== 'missing_ordinary_rule_still_formats') {
        $rules[] = 'required_if:mode,sale%';
    }
    try {
        $result['round11'][$case] = recordValidation(
            ['items' => ['blue' => $row], 'mode' => 'blue'],
            ['items.*.name' => $rules],
        );
    } catch (ValueError $failure) {
        $result['round11'][$case] = ['format_error' => $failure->getMessage()];
    }
}

// Distinct submitted values share a single restored validation error key.
foreach ([
    'bail' => [[], ['bail', 'required', 'required_if:mode,sale%']],
    'implicit' => [[], ['string', 'required_if:mode,sale', 'required_if:mode,sale%']],
    'first_rule_runs' => [[], ['max:1', 'bail', 'required_if:mode,sale%']],
    'format_reached' => [['name' => 'ok'], ['bail', 'required', 'required_if:mode,sale%']],
] as $case => [$literal, $nestedRules]) {
    try {
        $result['round12'][$case] = recordValidation(
            ['items' => ['a.b' => $literal, 'a' => ['b' => ['name' => 'ok']]], 'mode' => 'sale'],
            ['items.a\.b.name' => ['required'], 'items.a.*.name' => $nestedRules],
        );
    } catch (ValueError $failure) {
        $result['round12'][$case] = ['format_error' => $failure->getMessage()];
    }
}
$result['round12']['password'] = recordValidation(
    ['items' => ['strong' => ['password' => 'abc'], 'plain' => ['password' => 'abc']]],
    ['items.*.password' => \Illuminate\Validation\Rule::forEach(static fn ($value, $path) =>
        $path === 'items.strong.password' ? ['bail', Password::min(8)->numbers()->symbols()] : ['string']
    )],
);

foreach (['wildcard' => 'items.*.b', 'concrete' => 'items.blue.b'] as $case => $parameter) {
    $result['round8']['date_equals'][$case] = recordValidation(
        $dates,
        ['items.*.a' => ['date_equals:'.$parameter]],
        ['date_equals' => 'Dates must match.'],
    );
}
$result['round8']['json_comparison'] = recordValidation(
    ['items' => ['blue' => [], 'red' => []], 'mode' => 'blue'],
    ['items.*.name' => ['required_if:mode,*']],
);
$result['round8']['wildcard_only'] = $selectorResults['items.*.needed'];

foreach (['string' => 'stop', 'integral_float' => 1.0, 'scientific' => 1.0e-5] as $case => $decoy) {
    $result['round8']['display'][$case] = recordValidation(
        ['items' => ['a.b.c' => ['flag' => 'go'], 'a' => ['b' => ['c' => ['flag' => $decoy]]]]],
        ['items.*.name' => ['required_if:items.*.flag,go']],
        ['required_if' => "Seen \":value\".\n"],
    );
}

$parameterCases = [
    'wildcard' => ['blue', '*'],
    'number' => [42, '42'],
    'decimal' => [1.5, '1.5'],
    'true' => [true, 'true'],
    'false' => [false, 'false'],
    'null' => [null, 'null'],
    'percent' => ['100%', '100%%'],
    'numbered_capture' => ['sale-blue', 'sale-%1$s'],
    'percent_before_capture' => ['%-blue', '%%-*'],
];
foreach ($parameterCases as $case => [$mode, $parameter]) {
    $result['round9']['parameters'][$case] = recordValidation(
        ['items' => ['blue' => [], 'red' => []], 'mode' => $mode],
        ['items.*.name' => ['required_if:mode,'.$parameter]],
        ['required_if' => 'A name is required.'],
    );
}
$result['round9']['parameters']['without_capture'] = recordValidation(
    ['items' => ['blue' => [], 'red' => []], 'mode' => '100%%'],
    ['items.blue.name' => ['required_if:mode,100%%']],
    ['required_if' => 'A name is required.'],
);
$result['round9']['parameters']['percent_in_dependency_path'] = recordValidation(
    ['items' => ['blue' => ['100%' => 'go'], 'red' => ['100%' => 'stop']]],
    ['items.*.name' => ['required_if:items.*.100%%,go']],
    ['required_if' => 'A name is required.'],
);

// With captures, Laravel formats all dependent parameters after encoding
// literal dots. Without captures, even a lone percent stays literal.
foreach ([
    'integer' => [[7 => [], 8 => []], '07', '%02d'],
    'string_precision' => [['blue' => [], 'red' => []], 'bl', '%1$.2s'],
    'ordinary_capture' => [['blue' => [], 'red' => []], 'blue', '%s'],
    'literal_percent' => [['blue' => [], 'red' => []], '100%', '100%%'],
    'float' => [[7 => [], 8 => []], '7.00', '%.2f'],
    'hex' => [[10 => [], 11 => []], '0a', '%02x'],
    'trailing_percent' => [['blue' => [], 'red' => []], 'sale%', 'sale%'],
] as $case => [$items, $mode, $parameter]) {
    try {
        $result['round10'][$case] = recordValidation(
            ['items' => $items, 'mode' => $mode],
            ['items.*.name' => ['required_if:mode,'.$parameter]],
            ['required_if' => 'A name is required.'],
        );
    } catch (ValueError $failure) {
        $result['round10'][$case] = ['format_error' => $failure->getMessage()];
    }
}
$result['round10']['no_capture'] = recordValidation(
    ['items' => ['blue' => [], 'red' => []], 'mode' => 'sale%'],
    ['items.blue.name' => ['required_if:mode,sale%']],
    ['required_if' => 'A name is required.'],
);
$result['round10']['unless'] = recordValidation(
    ['items' => ['blue' => [], 'red' => []], 'mode' => 'bl'],
    ['items.*.name' => ['required_unless:mode,%1$.2s']],
    ['required_unless' => 'A name is required.'],
);

foreach (['wildcard' => 'items.*.needed', 'escaped' => $only] as $kind => $declaration) {
    $fixture = new EscapedSelectorFixture;
    $fixture->items = ['a.b.c' => ['extra' => true], 'a' => ['b' => ['c' => ['needed' => 'decoy']]]];
    $fixture->setErrorBag(['items.a.b.c.needed' => ['From full validation'], 'items.other.needed' => ['Other error']]);

    foreach (['missing', 'still_missing', 'present'] as $case) {
        if ($case === 'present') {
            $fixture->items['a.b.c']['needed'] = 'ok';
        }
        try {
            $validated = $fixture->validateOnly($only, [$declaration => ['required']]);
            $errors = $fixture->getErrorBag()->toArray();
        } catch (ValidationException $failure) {
            $validated = [];
            $errors = $failure->validator->errors()->toArray();
            // The Livewire validation hook installs the exception's bag
            // when it catches the exception during a component action.
            $fixture->setErrorBag($failure->validator->errors());
        }
        // A MessageBag reset can leave sparse indexes after deduplication.
        // Compare the ordered messages, which Oxwire represents as lists.
        $errors = array_map('array_values', $errors);
        $result['round9']['only'][$kind][$case] = ['errors' => (object) $errors, 'validated' => (object) $validated];
    }
}

echo json_encode($result, JSON_PRETTY_PRINT | JSON_THROW_ON_ERROR), "\n";
