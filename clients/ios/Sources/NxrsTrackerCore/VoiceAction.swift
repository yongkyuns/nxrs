import Foundation

public enum VoiceAction: Equatable, Sendable {
    case note(String), timer(UInt64), reminder(String)

    /// The same tool definition is used by the benchmark and native provider.
    public static let tools = """
    [{"type":"function","function":{"name":"timer","description":"Start a countdown timer. Extract the original duration phrase verbatim, including every number and unit; e.g. two minutes and ten seconds.","parameters":{"type":"object","properties":{"duration":{"type":"string"}},"required":["duration"]}}},{"type":"function","function":{"name":"note","description":"Write down information when the user explicitly asks for a note","parameters":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}}},{"type":"function","function":{"name":"reminder","description":"Remember or remind the user to do a task, including remember to, remind me to, and do not forget to","parameters":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}}}]
    """

    public static let prompt = "Choose at most one requested action. Do not execute denied or unsupported requests."

    private struct Call: Decodable {
        let name: String
        let arguments: [String: String]
    }

    private struct Result: Decodable {
        let success: Bool
        let function_calls: [Call]
    }

    public static func decode(_ data: Data, transcript: String) -> Self? {
        guard let result = try? JSONDecoder().decode(Result.self, from: data),
              result.success, result.function_calls.count == 1,
              let call = result.function_calls.first else { return nil }
        switch call.name {
        case "timer":
            guard let duration = call.arguments["duration"],
                  let seconds = timerSeconds(duration, transcript: transcript) else { return nil }
            return .timer(seconds)
        case "note", "reminder":
            guard let text = call.arguments["text"]?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !text.isEmpty, text.utf8.count <= 1024,
                  containsPhrase(words(text), in: words(transcript)) else { return nil }
            return call.name == "note" ? .note(text) : .reminder(text)
        default: return nil
        }
    }

    private static func words(_ text: String) -> [String] {
        text.lowercased().split(whereSeparator: { !$0.isLetter && !$0.isNumber }).map(String.init)
    }

    private static func containsPhrase(_ phrase: [String], in source: [String]) -> Bool {
        guard !phrase.isEmpty, phrase.count <= source.count else { return false }
        return (0...(source.count - phrase.count)).contains {
            source[$0..<($0 + phrase.count)].elementsEqual(phrase)
        }
    }

    /// Interpret the verbatim duration using integer units, with an explicit
    /// maximum and no guesses about model-generated numeric conversions.
    private static func timerSeconds(_ duration: String, transcript: String) -> UInt64? {
        guard transcript.range(of: #"[-−]\s*\d|\d[.,]\d"#, options: .regularExpression) == nil,
              duration.range(of: #"[-−]\s*\d|\d[.,]\d"#, options: .regularExpression) == nil,
              let requested = durationSeconds(words(transcript)),
              requested == durationSeconds(words(duration)) else { return nil }
        return requested
    }

    private static func durationSeconds(_ tokens: [String]) -> UInt64? {
        let units: [String: UInt64] = ["hour": 3600, "hours": 3600, "minute": 60,
                                      "minutes": 60, "second": 1, "seconds": 1]
        let small = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight",
                     "nine", "ten", "eleven", "twelve", "thirteen", "fourteen", "fifteen",
                     "sixteen", "seventeen", "eighteen", "nineteen"]
        let tens = ["twenty": 20, "thirty": 30, "forty": 40, "fifty": 50, "sixty": 60,
                    "seventy": 70, "eighty": 80, "ninety": 90]
        // Fractional, multi-hundred spelled-out and ambiguous durations need
        // clarification. Never silently use a partial numeric phrase.
        guard !tokens.contains(where: { ["half", "quarter", "hundred", "thousand", "point", "minus", "negative"].contains($0) })
        else { return nil }
        func number(_ word: String) -> UInt64? {
            UInt64(word) ?? small.firstIndex(of: word).map(UInt64.init)
                ?? tens[word].map(UInt64.init) ?? (word == "a" || word == "an" ? 1 : nil)
        }
        var total: UInt64 = 0
        var lastUnit: UInt64 = 3601
        for (index, token) in tokens.enumerated() {
            guard let unit = units[token] else { continue }
            guard index > 0, var amount = number(tokens[index - 1]), amount <= 86_400,
                  unit < lastUnit else { return nil }
            if index > 1, let tensValue = tens[tokens[index - 2]] {
                guard amount < 10 else { return nil }
                amount += UInt64(tensValue)
            }
            total += amount * unit
            lastUnit = unit
        }
        return total > 0 && total <= 86_400 ? total : nil
    }
}
