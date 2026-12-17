"""Expand compact stored checker evaluations to their public result shape."""


def expand_finding_dictionary(stored):
    if not isinstance(stored, dict):
        raise ValueError("stored evaluation is not an object")
    if stored.get("evaluation_encoding") != "finding_dictionary_v1":
        return stored

    results = stored.get("finding_results")
    findings = stored.get("findings")
    if not isinstance(results, list) or not isinstance(findings, list):
        raise ValueError("stored evaluation result dictionary is malformed")

    expanded = []
    for finding in findings:
        if not isinstance(finding, dict):
            raise ValueError("stored evaluation finding is malformed")
        index = finding.get("result")
        if type(index) is not int or not 0 <= index < len(results):
            raise ValueError("stored evaluation result index is invalid")
        result = results[index]
        if not isinstance(result, dict) or set(result) != {"status", "detail", "evidence"}:
            raise ValueError("stored evaluation result is malformed")
        expanded.append({"obligation": finding.get("obligation"), **result})

    output = {key: value for key, value in stored.items()
              if key not in {"evaluation_encoding", "finding_results", "findings"}}
    output["findings"] = expanded
    return output
