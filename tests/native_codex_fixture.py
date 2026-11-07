#!/usr/bin/env python3
"""Explicitly selected deterministic native-envelope fixture. Never a provider fallback."""
import json,os,pathlib,signal,subprocess,sys,time,uuid
args=sys.argv[1:]
if args==['--version']:
    print('codex-cli 0.166.0');raise SystemExit(0)
print('Menda test-owned Codex envelope fixture',file=sys.stderr,flush=True)
def argument(name): return args[args.index(name)+1]
repo=pathlib.Path(argument('-C'));schema=json.loads(pathlib.Path(argument('--output-schema')).read_text())
fields=schema['properties']['result']['anyOf'][0]['properties']
step='plan' if 'plan' in fields else 'implement' if 'files_changed' in fields else 'review' if 'verdict' in fields else 'assess'
prompt=sys.stdin.read();handoff=json.loads(prompt.rsplit('\n\n',1)[1]);task=handoff['requirements']['task_id']
state_root=pathlib.Path(argument('--output-schema')).parents[3]/'native-fixture-state';state_root.mkdir(exist_ok=True)
state=state_root/(task+'.json');counts=json.loads(state.read_text()) if state.exists() else {};counts[step]=counts.get(step,0)+1;state.write_text(json.dumps(counts))
scenario_file=state_root.parent/'native-scenario';scenario=scenario_file.read_text().strip() if scenario_file.exists() else 'happy'
session=args[args.index('resume')+1] if 'resume' in args else str(uuid.uuid4())
def event(value): print(json.dumps(value),flush=True)
event(dict(type='thread.started',thread_id=session));event(dict(type='turn.started'))
if scenario=='fail_plan' and step=='plan' or scenario=='auth_lost' and step=='implement':
    event(dict(type='turn.failed',error={'message':'explicit test auth/model failure'}));raise SystemExit(0)
if scenario in ('slow','delayed') and step=='implement':
    (repo/'native-running').write_text('running')
    time.sleep(60 if scenario=='slow' else 3)
if scenario=='readonly_mutation' and step=='review': (repo/'unexpected-review-edit').write_text('must block')
verification={'checks':[],'gaps':[]}
if step in ('implement','review'):
    if step=='implement':
        (repo/'greeting.py').write_text("def greeting(name='world'):\n    return f'Hello, {name}!'\n")
        (repo/'test_greeting.py').write_text("import unittest\nfrom greeting import greeting\nclass GreetingTest(unittest.TestCase):\n    def test_greeting(self):\n        self.assertEqual(greeting(), 'Hello, world!')\n")
    result=subprocess.run([sys.executable,'-m','unittest','-v'],cwd=repo,capture_output=True,text=True,env={**os.environ,'PYTHONDONTWRITEBYTECODE':'1'},timeout=15)
    event({'type':'item.completed','item':{'id':'command-test','type':'command_execution','command':'python3 -m unittest -v','exit_code':result.returncode,'aggregated_output':result.stdout+result.stderr}})
    verification={'checks':[{'command':'python3 -m unittest -v','working_directory':str(repo),'status':'passed' if result.returncode==0 else 'failed','exit_code':result.returncode,'reason':'Actual disposable project test','evidence':['stdout.log']}],'gaps':[]}
if step=='plan': output={'plan':['Add greeting and a unittest'],'acceptance_criteria':['The greeting test passes'],'exclusions':['No unrelated changes'],'verification_requirements':['Run python3 -m unittest -v'],'assignment':'Add greeting.py and test_greeting.py; preserve all original dirty files.'}
elif step=='implement': output={'summary':'Added greeting and a passing test','files_changed':['greeting.py','test_greeting.py'],'verification':verification}
elif step=='review':
    changes=scenario=='review_changes' and counts[step]==1 or scenario=='exhaust_revisions'
    output={'verdict':'changes_requested' if changes else 'approved','summary':'Independent review of greeting','findings':[{'id':'F1','description':'Improve the greeting test'}] if changes else [],'verification':verification}
else:
    changes=handoff['review']['verdict']=='changes_requested' or handoff.get('human_feedback') is not None
    output={'action':'revise' if changes else 'ready_for_human','reason':'Apply the review feedback' if changes else 'Greeting and verification satisfy the requirements','instructions':'Improve the greeting test' if changes else None,'review_execution_id':'wrong-review' if scenario=='assess_invalid' else handoff['review_execution_id'],'accepted_findings':[f['id'] for f in handoff['review']['findings']] if changes else [],'disputed_findings':[]}
if scenario=='missing_verification' and step=='implement': output.pop('verification')
value={'status':'success','result':output,'intervention':None}
if scenario=='permission_denied' and step=='implement': value={'status':'needs_intervention','result':None,'intervention':{'reason':'Native permission denied','requested_information':'Choose an available check','verification':{'checks':[],'gaps':['Test command unavailable under declared policy']}}}
pathlib.Path(argument('-o')).write_text(json.dumps(value))
event({'type':'item.completed','item':{'id':'final','type':'agent_message','text':json.dumps(value)}});event(dict(type='turn.completed',usage={'input_tokens':1,'output_tokens':1}))
