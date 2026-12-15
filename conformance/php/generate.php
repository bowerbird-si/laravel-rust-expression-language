<?php

// Runs every case in ../cases/*.json through symfony/expression-language v8.2.1 and writes
// self-contained fixtures to ../fixtures/<group>.json plus ../fixtures/manifest.json.

declare(strict_types=1);

require __DIR__ . '/vendor/autoload.php';

use Psr\Cache\CacheItemInterface;
use Psr\Cache\CacheItemPoolInterface;
use Symfony\Component\Cache\Adapter\ArrayAdapter;
use Symfony\Component\Cache\Adapter\TraceableAdapter;
use Symfony\Component\ExpressionLanguage\ConstantFunctionProvider;
use Symfony\Component\ExpressionLanguage\Exception\DivisionByZeroError;
use Symfony\Component\ExpressionLanguage\Exception\InvalidArgumentException as ElInvalidArgumentException;
use Symfony\Component\ExpressionLanguage\Exception\LogicException as ElLogicException;
use Symfony\Component\ExpressionLanguage\Exception\RuntimeException as ElRuntimeException;
use Symfony\Component\ExpressionLanguage\Exception\TypeError as ElTypeError;
use Symfony\Component\ExpressionLanguage\ExpressionFunction;
use Symfony\Component\ExpressionLanguage\ExpressionFunctionProviderInterface;
use Symfony\Component\ExpressionLanguage\ExpressionLanguage;
use Symfony\Component\ExpressionLanguage\Lexer;
use Symfony\Component\ExpressionLanguage\Parser;
use Symfony\Component\ExpressionLanguage\SyntaxError;

final class FixtureConstants
{
    public const ROLE_ADMIN = 'admin';
    public const ROLE_USER = 'user';
    public const SECRET = 'secret';
}

enum FixtureUnitEnum
{
    case Alpha;
    case Beta;
}

enum FixtureBackedEnum: string
{
    case Active = 'active';
    case Disabled = 'disabled';
}

final class FixtureObject
{
    /** @var array<string, mixed> */
    private array $props;

    /** @var array<string, mixed> */
    private array $methods;

    private int $counter = 0;

    /**
     * @param array<string, mixed> $props
     * @param array<string, mixed> $methods
     */
    public function __construct(array $props = [], array $methods = [])
    {
        $this->props = $props;
        $this->methods = $methods;
        foreach ($props as $k => $v) {
            $this->{$k} = $v;
        }
    }

    public function __get(string $name): mixed
    {
        if (array_key_exists($name, $this->props)) {
            return $this->props[$name];
        }

        return null;
    }

    public function __isset(string $name): bool
    {
        return isset($this->props[$name]);
    }

    /** @param list<mixed> $arguments */
    public function __call(string $name, array $arguments): mixed
    {
        if ($name === 'next' && ($this->methods['next'] ?? null) === '__counter__') {
            return ++$this->counter;
        }
        if ($name === 'fail' && ($this->methods['fail'] ?? null) === '__fail__') {
            throw new ElRuntimeException('Short-circuit violated: fail() was called.');
        }
        if (!array_key_exists($name, $this->methods)) {
            throw new ElRuntimeException(sprintf('Unable to call method "%s" of object "%s".', $name, self::class));
        }

        $spec = $this->methods[$name];
        if (is_array($spec) && ($spec['__kind'] ?? null) === 'dispatch') {
            foreach ($spec['cases'] as $entry) {
                if ($entry['args'] === $arguments) {
                    return $entry['return'];
                }
            }
            if (array_key_exists('default', $spec)) {
                return $spec['default'];
            }
            throw new ElRuntimeException(sprintf('Unexpected arguments for method "%s".', $name));
        }

        return $spec;
    }
}

final class StrictFixtureObject
{
    public mixed $foo = null;
    public mixed $bar = null;

    public function __construct(?array $props = null)
    {
        if ($props !== null) {
            foreach ($props as $k => $v) {
                $this->{$k} = $v;
            }
        }
    }

    public function bar(): mixed
    {
        return null;
    }

    public function add(int $a, int $b): int
    {
        return $a + $b;
    }

    public function echo_arg(mixed $x): mixed
    {
        return $x;
    }

    public function not(): bool
    {
        return true;
    }
}

final class CustomTestProvider implements ExpressionFunctionProviderInterface
{
    public function getFunctions(): array
    {
        return [
            new ExpressionFunction(
                'identity',
                static fn (string $v): string => $v,
                static fn (array $values, mixed $v): mixed => $v,
            ),
            new ExpressionFunction(
                'upper',
                static fn (string $v): string => sprintf('strtoupper(%s)', $v),
                static fn (array $values, string $v): string => strtoupper($v),
            ),
            new ExpressionFunction(
                'add_with_ctx',
                static fn (string $a): string => sprintf('(%s + ($offset ?? 0))', $a),
                static fn (array $values, int $a): int => $a + (int) ($values['offset'] ?? 0),
            ),
            new ExpressionFunction(
                'join_args',
                static fn (string ...$args): string => sprintf('implode("-", [%s])', implode(', ', $args)),
                static fn (array $values, string ...$args): string => implode('-', $args),
            ),
        ];
    }
}

/** @param mixed $val */
function decodeInputValue(mixed $val): mixed
{
    if (!is_array($val) || !isset($val['t'])) {
        return $val;
    }

    return match ($val['t']) {
        'null' => null,
        'bool' => (bool) $val['v'],
        'int' => (int) $val['v'],
        'float' => match ($val['v']) {
            'INF' => INF,
            '-INF' => -INF,
            'NAN' => NAN,
            default => (float) $val['v'],
        },
        'string' => (string) $val['v'],
        'list' => array_map(decodeInputValue(...), $val['v']),
        'map' => (static function (array $entries): array {
            $out = [];
            foreach ($entries as [$k, $v]) {
                $dk = decodeInputValue($k);
                $out[$dk] = decodeInputValue($v);
            }

            return $out;
        })($val['v']),
        'std_object' => (static function (array $props): object {
            $obj = new stdClass();
            foreach ($props as $k => $v) {
                $obj->{$k} = decodeInputValue($v);
            }

            return $obj;
        })($val['props'] ?? []),
        'object' => (static function (array $spec): FixtureObject {
            $props = [];
            foreach ($spec['props'] ?? [] as $k => $v) {
                $props[$k] = decodeInputValue($v);
            }
            $methods = [];
            foreach ($spec['methods'] ?? [] as $k => $v) {
                if ($v === '__counter__' || $v === '__fail__') {
                    $methods[$k] = $v;
                } elseif (is_array($v) && ($v['__kind'] ?? null) === 'dispatch') {
                    $cases = [];
                    foreach ($v['cases'] as $entry) {
                        $cases[] = [
                            'args' => array_map(decodeInputValue(...), $entry['args']),
                            'return' => decodeInputValue($entry['return']),
                        ];
                    }
                    $d = ['__kind' => 'dispatch', 'cases' => $cases];
                    if (array_key_exists('default', $v)) {
                        $d['default'] = decodeInputValue($v['default']);
                    }
                    $methods[$k] = $d;
                } else {
                    $methods[$k] = decodeInputValue($v);
                }
            }

            return new FixtureObject($props, $methods);
        })($val),
        'strict_object' => (static function (array $spec): StrictFixtureObject {
            $props = [];
            foreach ($spec['props'] ?? [] as $k => $v) {
                $props[$k] = decodeInputValue($v);
            }

            return new StrictFixtureObject($props);
        })($val),
        default => throw new InvalidArgumentException("Unknown input value type: {$val['t']}"),
    };
}

/** @return array<string, mixed> */
function encodeOutputValue(mixed $val): array
{
    if ($val === null) {
        return ['t' => 'null'];
    }
    if (is_bool($val)) {
        return ['t' => 'bool', 'v' => $val];
    }
    if (is_int($val)) {
        return ['t' => 'int', 'v' => $val];
    }
    if (is_float($val)) {
        if (is_nan($val)) {
            return ['t' => 'float', 'v' => 'NAN'];
        }
        if (is_infinite($val)) {
            return ['t' => 'float', 'v' => $val > 0 ? 'INF' : '-INF'];
        }

        return ['t' => 'float', 'v' => $val];
    }
    if (is_string($val)) {
        return ['t' => 'string', 'v' => $val];
    }
    if (is_array($val)) {
        if (array_is_list($val)) {
            return ['t' => 'list', 'v' => array_map(encodeOutputValue(...), $val)];
        }
        $entries = [];
        foreach ($val as $k => $v) {
            $entries[] = [encodeOutputValue($k), encodeOutputValue($v)];
        }

        return ['t' => 'map', 'v' => $entries];
    }
    if ($val instanceof BackedEnum) {
        return [
            't' => 'enum',
            'class' => $val::class,
            'name' => $val->name,
            'value' => encodeOutputValue($val->value),
        ];
    }
    if ($val instanceof UnitEnum) {
        return [
            't' => 'enum',
            'class' => $val::class,
            'name' => $val->name,
        ];
    }

    throw new RuntimeException('Cannot encode output value of type ' . get_debug_type($val));
}

function classifyError(Throwable $e): array
{
    $kind = match (true) {
        $e instanceof SyntaxError => 'SyntaxError',
        $e instanceof DivisionByZeroError || $e instanceof \DivisionByZeroError => 'DivisionByZeroError',
        $e instanceof ElTypeError || $e instanceof \TypeError => 'TypeError',
        $e instanceof ElInvalidArgumentException || $e instanceof \InvalidArgumentException => 'InvalidArgumentException',
        $e instanceof ElLogicException || $e instanceof \LogicException => 'LogicException',
        $e instanceof ElRuntimeException || $e instanceof \RuntimeException => 'RuntimeException',
        default => $e::class,
    };

    return [
        'ok' => false,
        'error_kind' => $kind,
        'message' => $e->getMessage(),
    ];
}

function buildFlags(array $flagNames): int
{
    $flags = 0;
    foreach ($flagNames as $name) {
        $flags |= match ($name) {
            'IGNORE_UNKNOWN_VARIABLES' => Parser::IGNORE_UNKNOWN_VARIABLES,
            'IGNORE_UNKNOWN_FUNCTIONS' => Parser::IGNORE_UNKNOWN_FUNCTIONS,
            default => throw new InvalidArgumentException("Unknown flag: $name"),
        };
    }

    return $flags;
}

function buildLanguage(array $case): ExpressionLanguage
{
    $providers = [];
    if (!empty($case['use_custom_provider'])) {
        $providers[] = new CustomTestProvider();
    }
    if (isset($case['allowed_constants'])) {
        $providers[] = new ConstantFunctionProvider($case['allowed_constants']);
    }

    return new ExpressionLanguage(null, $providers);
}

/** @param array<string, mixed> $case */
function runCase(array $case): array
{
    $fn = $case['fn'];
    try {
        return match ($fn) {
            'tokenize' => (static function (array $case): array {
                $lexer = new Lexer();
                $stream = $lexer->tokenize($case['expression']);
                $tokens = [];
                while (true) {
                    $tok = $stream->current;
                    $tokens[] = [
                        'type' => $tok->type,
                        'value' => encodeOutputValue($tok->value),
                        'cursor' => $tok->cursor,
                    ];
                    if ($stream->isEOF()) {
                        break;
                    }
                    $stream->next();
                }

                return ['ok' => true, 'tokens' => $tokens];
            })($case),

            'parse_dump' => (static function (array $case): array {
                $el = buildLanguage($case);
                $names = $case['names'] ?? [];
                $flags = buildFlags($case['flags'] ?? []);
                $parsed = $el->parse($case['expression'], $names, $flags);

                return [
                    'ok' => true,
                    'dump' => $parsed->getNodes()->dump(),
                ];
            })($case),

            'lint' => (static function (array $case): array {
                $el = buildLanguage($case);
                $names = $case['names'] ?? [];
                $flags = buildFlags($case['flags'] ?? []);
                $el->lint($case['expression'], $names, $flags);

                return ['ok' => true];
            })($case),

            'evaluate' => (static function (array $case): array {
                $el = buildLanguage($case);
                $values = [];
                foreach ($case['values'] ?? [] as $k => $v) {
                    $values[$k] = decodeInputValue($v);
                }

                $prevHandler = set_error_handler(static function (int $severity, string $message): bool {
                    if ($severity & (E_WARNING | E_USER_WARNING)) {
                        throw new ElRuntimeException($message);
                    }
                    return false;
                });
                try {
                    if (!empty($case['reuse_parsed_with_null_first'])) {
                        $parsed = $el->parse($case['expression'], array_keys($values));
                        $el->evaluate($parsed, array_fill_keys(array_keys($values), null));
                        $result = $el->evaluate($parsed, $values);
                    } else {
                        $result = $el->evaluate($case['expression'], $values);
                    }
                } finally {
                    restore_error_handler();
                }

                return [
                    'ok' => true,
                    'value' => encodeOutputValue($result),
                ];
            })($case),

            'constant_provider_init' => (static function (array $case): array {
                new ConstantFunctionProvider($case['allowed_constants']);
                return ['ok' => true];
            })($case),

            'register_after_use' => (static function (array $case): array {
                $el = new ExpressionLanguage();
                match ($case['after']) {
                    'parse' => $el->parse('1 + 1', []),
                    'evaluate' => $el->evaluate('1 + 1'),
                    default => throw new InvalidArgumentException("Unknown after: {$case['after']}"),
                };
                match ($case['method']) {
                    'register' => $el->register('fn', static fn () => '1', static fn () => 1),
                    'addFunction' => $el->addFunction(new ExpressionFunction('fn', static fn () => '1', static fn () => 1)),
                    'registerProvider' => $el->registerProvider(new CustomTestProvider()),
                    default => throw new InvalidArgumentException("Unknown method: {$case['method']}"),
                };
                return ['ok' => true];
            })($case),

            'cache_key' => (static function (array $case): array {
                $keys = [];
                $pool = new class($keys) implements CacheItemPoolInterface {
                    /** @var array<string, mixed> */
                    private array $store = [];
                    public function __construct(public array &$keys) {}
                    public function getItem(string $key): CacheItemInterface {
                        $this->keys[] = $key;
                        $store = &$this->store;
                        return new class($key, $store) implements CacheItemInterface {
                            private mixed $val;
                            private bool $hit;
                            public function __construct(private string $key, private array &$store) {
                                $this->hit = array_key_exists($key, $store);
                                $this->val = $this->hit ? $store[$key] : null;
                            }
                            public function getKey(): string { return $this->key; }
                            public function get(): mixed { return $this->val; }
                            public function isHit(): bool { return $this->hit; }
                            public function set(mixed $value): static { $this->val = $value; return $this; }
                            public function expiresAt(?DateTimeInterface $expiration): static { return $this; }
                            public function expiresAfter(int|DateInterval|null $time): static { return $this; }
                            public function persist(): void { $this->store[$this->key] = $this->val; }
                        };
                    }
                    public function getItems(array $keys = []): iterable { return []; }
                    public function hasItem(string $key): bool { return array_key_exists($key, $this->store); }
                    public function clear(): bool { $this->store = []; return true; }
                    public function deleteItem(string $key): bool { unset($this->store[$key]); return true; }
                    public function deleteItems(array $keys): bool { return true; }
                    public function save(CacheItemInterface $item): bool {
                        if (method_exists($item, 'persist')) { $item->persist(); }
                        return true;
                    }
                    public function saveDeferred(CacheItemInterface $item): bool { return $this->save($item); }
                    public function commit(): bool { return true; }
                };

                $el = new ExpressionLanguage($pool);
                foreach ($case['calls'] as $call) {
                    $flags = buildFlags($call['flags'] ?? []);
                    $el->parse($call['expression'], $call['names'] ?? [], $flags);
                }

                return [
                    'ok' => true,
                    'cache_get_keys' => $keys,
                ];
            })($case),

            'cache_lru' => (static function (array $case): array {
                $cache = new TraceableAdapter(new ArrayAdapter());
                $el = new ExpressionLanguage($cache);
                $limit = (int) $case['fill_count'];
                for ($i = 0; $i < $limit; ++$i) {
                    $el->parse((string) $i, []);
                }
                foreach ($case['touch_before_evict'] as $expr) {
                    $el->parse((string) $expr, []);
                }
                $el->parse((string) $case['evict_trigger'], []);
                $cache->clearCalls();

                $results = [];
                foreach ($case['probe'] as $expr) {
                    $cache->clearCalls();
                    $el->parse((string) $expr, []);
                    $results[(string) $expr] = array_column($cache->getCalls(), 'name');
                }

                return [
                    'ok' => true,
                    'probe_pool_calls' => $results,
                ];
            })($case),

            default => throw new InvalidArgumentException("Unknown fn: {$fn}"),
        };
    } catch (Throwable $e) {
        return classifyError($e);
    }
}

$casesDir = dirname(__DIR__) . '/cases';
$outDir = dirname(__DIR__) . '/fixtures';
@mkdir($outDir, 0o755, true);

$installed = json_decode((string) file_get_contents(__DIR__ . '/vendor/composer/installed.json'), true, flags: JSON_THROW_ON_ERROR);
$versions = [];
foreach ($installed['packages'] ?? $installed as $package) {
    $versions[$package['name']] = $package['version'];
}
ksort($versions);

$caseFiles = glob($casesDir . '/*.json') ?: [];
sort($caseFiles);

$manifestFiles = [];
$totalCases = 0;

foreach ($caseFiles as $file) {
    $group = basename($file, '.json');
    $spec = json_decode((string) file_get_contents($file), true, flags: JSON_THROW_ON_ERROR);
    $outCases = [];
    foreach ($spec['cases'] as $case) {
        $id = $case['id'];
        $input = $case;
        unset($input['id']);
        $outCases[] = [
            'id' => $id,
            'in' => $input,
            'out' => runCase($case),
        ];
    }

    $fixture = [
        'schema' => 1,
        'group' => $group,
        'cases' => $outCases,
    ];
    $filename = "$group.json";
    file_put_contents(
        "$outDir/$filename",
        json_encode($fixture, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE) . "\n"
    );
    $manifestFiles[$filename] = count($outCases);
    $totalCases += count($outCases);
}

$manifest = [
    'format_version' => 1,
    'generator' => 'conformance/php/generate.php',
    'php' => PHP_VERSION,
    'packages' => $versions,
    'files' => $manifestFiles,
    'total_cases' => $totalCases,
];

file_put_contents(
    "$outDir/manifest.json",
    json_encode($manifest, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE) . "\n"
);
