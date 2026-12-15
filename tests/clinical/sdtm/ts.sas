/*****************************************************************************
* Study    : XYZ-101
* Program  : sdtm/ts.sas
* Purpose  : Trial summary domain from protocol values
* Output   : sdtm.ts
*****************************************************************************/

%include "setup.sas";

data ts0;
  infile datalines dlm="|" dsd truncover;
  length tsparmcd $8 tsparm $40 tsval $200;
  input tsparmcd $ tsparm $ tsval $;
  datalines;
TITLE|Trial Title|A Study of XYZ in Adult Patients
PHASE|Trial Phase Classification|PHASE II TRIAL
TTYPE|Trial Type|EFFICACY
RANDOM|Trial is Randomized|Y
TBLIND|Trial Blinding Schema|DOUBLE BLIND
AGEMIN|Planned Minimum Age of Subjects|P18Y
AGEMAX|Planned Maximum Age of Subjects|P80Y
NARMS|Planned Number of Arms|3
SPONSOR|Clinical Study Sponsor|SYNTHETIC SPONSOR
;
run;

proc sql noprint;
  select count(*) into :narmplan trimmed
    from ts0
    where tsparmcd = "NARMS";
quit;

data ts1;
  length studyid $12 domain $2;
  set ts0;
  studyid = "&studyid";
  domain  = "TS";
  if tsparmcd = "NARMS" then tsval = "&ntrt";
run;

proc sort data=ts1;
  by tsparmcd;
run;

data sdtm.ts(label="Trial Summary");
  retain studyid domain tsseq tsparmcd tsparm tsval;
  set ts1;
  by tsparmcd;
  if first.tsparmcd then tsseq = 0;
  tsseq + 1;
  keep studyid domain tsseq tsparmcd tsparm tsval;
run;
