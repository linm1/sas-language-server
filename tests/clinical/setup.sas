/*****************************************************************************
* Study    : XYZ-101 (synthetic study, no real subject data)
* Program  : setup.sas
* Purpose  : Study environment: options, libraries, global macro variables
* Usage    : Included at the top of every program, run from the study root
*****************************************************************************/

options mprint nosymbolgen nomlogic missing=' ' nodate nonumber
        mergenoby=error yearcutoff=1940 validvarname=upcase
        orientation=landscape;

%global studyid cutdtc cutdt rootdir rawpath sdtmpath adampath outpath;
%global trt1 trt2 trt3 ntrt;

%let studyid  = XYZ-101;
%let cutdtc   = 2025-06-30;
%let cutdt    = %sysfunc(inputn(&cutdtc, yymmdd10.));
%let rootdir  = .;
%let rawpath  = &rootdir/data/raw;
%let sdtmpath = &rootdir/data/sdtm;
%let adampath = &rootdir/data/adam;
%let outpath  = &rootdir/output;

%let trt1 = Placebo;
%let trt2 = XYZ 50 mg;
%let trt3 = XYZ 100 mg;
%let ntrt = 3;

libname raw  "&rawpath" access=readonly;
libname sdtm "&sdtmpath";
libname adam "&adampath";

%include "formats.sas";

title;
footnote;

%if %sysfunc(libref(raw)) ne 0 %then %do;
  %put NOTE: Library RAW is not assigned in this session.;
%end;

%put NOTE: Environment set for study &studyid with data cutoff &cutdtc..;
